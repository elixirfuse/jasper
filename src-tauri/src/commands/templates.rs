//! Tauri command handlers for the template system.
//!
//! Mirrors Obsidian's built-in template engine (QD substitution, EH-0020):
//!   - `{{title}}` → active file basename (without .md)
//!   - `{{date}}` / `{{date:format}}` → current date (default YYYY-MM-DD)
//!   - `{{time}}` / `{{time:format}}` → current time (default HH:mm)
//!
//! Date/time formatting uses a minimal chrono-free token expander (YYYY, MM,
//! DD, HH, mm, ss) so no new dependency is needed. Template folder location and
//! date/time format defaults are read from per-vault config.

use serde::Serialize;
use tauri::State;

use super::helpers::with_root;
use crate::{fsio, AppState, VaultError};

/// Result of expanding a template file.
#[derive(Debug, Serialize)]
pub struct TemplateExpansion {
    /// The expanded body text (everything after frontmatter, or the full text
    /// if there is no frontmatter).
    pub body: String,
    /// Frontmatter key-value pairs parsed from the template (empty if the
    /// template has no frontmatter).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub frontmatter: Vec<TemplateFrontmatterEntry>,
}

/// A single frontmatter entry for template-property injection.
#[derive(Debug, Serialize)]
pub struct TemplateFrontmatterEntry {
    pub key: String,
    pub value: String,
}

/// Minimal frontmatter extraction: `---\n...\n---`.
/// Returns `(frontmatter_raw, body)` where frontmatter_raw excludes the
/// delimiter lines. Returns empty string + full body if no frontmatter.
fn split_frontmatter(content: &str) -> (&str, &str) {
    const NEWLINE_CHARS: &[char] = &['\r', '\n'];
    // Strip leading blank lines
    let trimmed = content.trim_start_matches(NEWLINE_CHARS);
    if !trimmed.starts_with("---") {
        return ("", content);
    }
    // Skip the opening "---" and one newline
    let after_open = &trimmed[3..];
    let after_open = after_open.trim_start_matches(NEWLINE_CHARS);

    // Find end delimiter: look for newline + --- at start of a line
    if let Some(end_idx) = after_open.find("\n---") {
        let fm = &after_open[..end_idx];
        let fm_clean = fm.trim_end_matches(NEWLINE_CHARS);
        let rest = &after_open[end_idx + 4..]; // skip "\n---"
        let rest = rest.trim_start_matches(NEWLINE_CHARS);
        return (fm_clean, rest);
    }
    if let Some(end_idx) = after_open.find("\r\n---") {
        let fm = &after_open[..end_idx];
        let fm_clean = fm.trim_end_matches(NEWLINE_CHARS);
        let rest = &after_open[end_idx + 5..]; // skip "\r\n---"
        let rest = rest.trim_start_matches(NEWLINE_CHARS);
        return (fm_clean, rest);
    }
    ("", content)
}

/// Parse simple YAML frontmatter lines into key-value pairs.
/// Only handles `key: value` and `key: "quoted value"` forms.
fn parse_simple_frontmatter(fm: &str) -> Vec<TemplateFrontmatterEntry> {
    let mut entries = Vec::new();
    for line in fm.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(colon) = line.find(':') {
            let key = line[..colon].trim().to_owned();
            if key.is_empty() {
                continue;
            }
            let raw_val = line[colon + 1..].trim();
            // Strip surrounding quotes
            let val = if (raw_val.starts_with('"') && raw_val.ends_with('"'))
                || (raw_val.starts_with('\'') && raw_val.ends_with('\''))
            {
                raw_val[1..raw_val.len() - 1].to_owned()
            } else {
                raw_val.to_owned()
            };
            entries.push(TemplateFrontmatterEntry { key, value: val });
        }
    }
    entries
}

/// Substitute template variables in `content`.
///
/// Supported variables:
///   - `{{title}}` → replaced with `title` (case-insensitive)
///   - `{{date}}` / `{{date:format}}` → current date
///   - `{{time}}` / `{{time:format}}` → current time
///
/// The `date_format` and `time_format` parameters are the defaults used when
/// no explicit format is given (e.g. `{{date}}` uses `date_format`).
pub fn substitute_template_vars(
    content: &str,
    title: &str,
    date_format: &str,
    time_format: &str,
) -> String {
    let now = std::time::SystemTime::now();
    let mut out = String::with_capacity(content.len() + 64);
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        // Look for "{{"
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i;
            i += 2;
            // Scan to "}}"
            let var_start = i;
            while i + 1 < len && !(bytes[i] == b'}' && bytes[i + 1] == b'}') {
                i += 1;
            }
            if i + 1 < len {
                // Found closing }}
                let var_content = &content[var_start..i];
                i += 2; // skip }}

                // Parse the variable: "title" or "date:format" or "time:format"
                let (var_name, var_fmt) = match var_content.find(':') {
                    Some(colon) => (&var_content[..colon], Some(&var_content[colon + 1..])),
                    None => (var_content, None),
                };

                let var_lower = var_name.trim().to_lowercase();
                if var_lower == "title" {
                    out.push_str(title);
                } else if var_lower == "date" {
                    let fmt = var_fmt.unwrap_or(date_format);
                    out.push_str(&format_time(now, fmt));
                } else if var_lower == "time" {
                    let fmt = var_fmt.unwrap_or(time_format);
                    out.push_str(&format_time(now, fmt));
                } else {
                    // Unknown variable — keep verbatim
                    out.push_str(&content[start..i]);
                }
                continue;
            }
            // No closing }} — treat as literal
            out.push_str(&content[start..]);
            break;
        }
        // Copy a single UTF-8 char
        let c = content[i..].chars().next().unwrap_or('\0');
        out.push(c);
        i += c.len_utf8();
    }

    out
}

/// Format a `SystemTime` according to a strftime-like format string.
/// Supports: YYYY, YY, MM, DD, HH, mm, ss. All other characters pass through.
fn format_time(t: std::time::SystemTime, fmt: &str) -> String {
    // Convert SystemTime to UTC datetime components
    let dur = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();

    // Days since Unix epoch
    let days = (secs / 86400) as i64;
    let time_of_day = (secs % 86400) as u32;

    let hours = time_of_day / 3600;
    let minutes = (time_of_day % 3600) / 60;
    let seconds = time_of_day % 60;

    // Convert days since epoch to year/month/day using a civil calendar
    // algorithm (Howard Hinnant's formula).
    let (year, month, day) = civil_from_days(days);

    let mut out = String::with_capacity(fmt.len() + 8);
    let chars: Vec<char> = fmt.chars().collect();
    let mut i = 0;
    // Match tokens against the CHAR slice, never `&fmt[i..]` byte slices: `i`
    // counts chars, so byte-indexing panics on any multi-byte format string
    // (e.g. `YYYY年MM月`, common in CJK locales).
    while i < chars.len() {
        let four: String = chars[i..(i + 4).min(chars.len())].iter().collect();
        if four == "YYYY" {
            out.push_str(&format!("{:04}", year));
            i += 4;
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let matched = match two.as_str() {
            "YY" => {
                out.push_str(&format!("{:02}", year % 100));
                true
            }
            "MM" => {
                out.push_str(&format!("{:02}", month));
                true
            }
            "DD" => {
                out.push_str(&format!("{:02}", day));
                true
            }
            "HH" => {
                out.push_str(&format!("{:02}", hours));
                true
            }
            "mm" => {
                out.push_str(&format!("{:02}", minutes));
                true
            }
            "ss" => {
                out.push_str(&format!("{:02}", seconds));
                true
            }
            _ => false,
        };
        if matched {
            i += 2;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Convert days since Unix epoch to (year, month, day).
/// Uses Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

/// Read the template folder and date/time format from per-vault config.
fn template_config(state: &State<AppState>) -> (String, String, String) {
    let guard = state
        .active_vault_config
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let folder = guard
        .get("template_folder_location")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_owned();
    let date_fmt = guard
        .get("template_date_format")
        .and_then(|v| v.as_str())
        .unwrap_or("YYYY-MM-DD")
        .to_owned();
    let time_fmt = guard
        .get("template_time_format")
        .and_then(|v| v.as_str())
        .unwrap_or("HH:mm")
        .to_owned();
    (folder, date_fmt, time_fmt)
}

/// Expand a template file: read it, substitute `{{title}}`/`{{date}}`/`{{time}}`,
/// and return the body + any parsed frontmatter.
///
/// `title` is the basename of the target file (without .md extension) used for
/// `{{title}}` substitution. `at_cursor_start` controls whether frontmatter is
/// separated: when true (cursor at position 0,0), the entire expanded content
/// replaces the document, so frontmatter stays inline; when false, frontmatter
/// is split out so the caller can merge it into existing note properties.
#[tauri::command]
pub fn expand_template(
    rel: String,
    title: String,
    at_cursor_start: bool,
    state: State<AppState>,
) -> Result<TemplateExpansion, VaultError> {
    with_root(&state, |root| {
        let raw = fsio::read_file_at(root, &rel)?;
        let (_folder, date_fmt, time_fmt) = template_config(&state);
        let expanded = substitute_template_vars(&raw, &title, &date_fmt, &time_fmt);

        if at_cursor_start {
            // Replace entire document — frontmatter stays inline.
            Ok(TemplateExpansion {
                body: expanded,
                frontmatter: Vec::new(),
            })
        } else {
            // Split frontmatter so the caller can merge it into existing properties.
            let (fm, body) = split_frontmatter(&expanded);
            let entries = if fm.is_empty() {
                Vec::new()
            } else {
                parse_simple_frontmatter(fm)
            };
            Ok(TemplateExpansion {
                body: body.to_owned(),
                frontmatter: entries,
            })
        }
    })
}

/// A single template file entry returned to the frontend.
#[derive(Debug, Serialize)]
pub struct TemplateEntry {
    /// Vault-relative path of the template file.
    pub path: String,
    /// Display name (relative to template folder, without .md extension).
    pub name: String,
}

/// List all .md files inside the configured template folder.
/// Returns an empty Vec if no template folder is configured.
#[tauri::command]
pub fn list_template_files(state: State<AppState>) -> Result<Vec<TemplateEntry>, VaultError> {
    with_root(&state, |root| {
        let guard = state
            .active_vault_config
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let folder = guard
            .get("template_folder_location")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_owned();
        drop(guard);

        if folder.is_empty() {
            return Ok(Vec::new());
        }

        // Walk only the template folder (not the whole vault) and filter for
        // .md files. A missing/misconfigured folder yields an empty list.
        let nodes = fsio::read_tree_under(root, &folder).unwrap_or_default();
        let folder_prefix = if folder.ends_with('/') {
            folder.clone()
        } else {
            format!("{}/", folder)
        };

        let mut templates: Vec<TemplateEntry> = nodes
            .iter()
            .filter(|n| {
                n.kind == "file"
                    && n.rel_path.starts_with(&folder_prefix)
                    && n.name.ends_with(".md")
            })
            .map(|n| {
                let name = n
                    .rel_path
                    .strip_prefix(&folder_prefix)
                    .unwrap_or(&n.rel_path)
                    .strip_suffix(".md")
                    .unwrap_or(&n.rel_path)
                    .to_owned();
                TemplateEntry {
                    path: n.rel_path.clone(),
                    name,
                }
            })
            .collect();

        templates.sort_by_key(|a| a.name.to_lowercase());
        Ok(templates)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitute_title() {
        let input = "# {{title}}\n\nCreated: {{date}}\nTime: {{time}}";
        let result = substitute_template_vars(input, "My Note", "YYYY-MM-DD", "HH:mm");
        assert!(result.starts_with("# My Note"));
        assert!(result.contains("Created: "));
        assert!(result.contains("Time: "));
        assert!(!result.contains("{{title}}"));
        assert!(!result.contains("{{date}}"));
        assert!(!result.contains("{{time}}"));
    }

    #[test]
    fn substitute_title_case_insensitive() {
        let result = substitute_template_vars("{{TITLE}} {{Title}} {{tItLe}}", "Test", "YY", "HH");
        assert_eq!(result, "Test Test Test");
    }

    #[test]
    fn substitute_date_with_custom_format() {
        let result =
            substitute_template_vars("{{date:YYYY}} {{date:MM-DD}}", "t", "YYYY-MM-DD", "HH:mm");
        // Should produce something like "2026 07-10"
        let parts: Vec<&str> = result.split_whitespace().collect();
        assert_eq!(parts.len(), 2);
        assert!(parts[0].parse::<u32>().is_ok()); // year
        assert!(parts[1].contains('-')); // MM-DD
    }

    #[test]
    fn substitute_time_with_custom_format() {
        let result = substitute_template_vars("{{time:HH:mm:ss}}", "t", "YYYY-MM-DD", "HH:mm");
        // Should look like "HH:MM:SS"
        let parts: Vec<&str> = result.split(':').collect();
        assert_eq!(parts.len(), 3);
        for p in &parts {
            assert!(p.parse::<u32>().is_ok());
        }
    }

    #[test]
    fn format_time_tokens() {
        let t = std::time::UNIX_EPOCH
            + std::time::Duration::from_secs(
                2026 * 365 * 86400 + 6 * 30 * 86400 + 10 * 86400 + 13 * 3600 + 45 * 60 + 30,
            );
        // Just check tokens don't panic and produce non-empty output
        let fmt = "YYYY-MM-DD HH:mm:ss";
        let out = format_time(t, fmt);
        assert_eq!(out.len(), 19); // "YYYY-MM-DD HH:mm:ss" → 19 chars
        assert!(out.chars().nth(4) == Some('-'));
        assert!(out.chars().nth(7) == Some('-'));
    }

    #[test]
    fn format_time_non_ascii_does_not_panic() {
        let t = std::time::UNIX_EPOCH;
        // Multi-byte chars before/around ASCII tokens must not byte-slice-panic.
        let out = format_time(t, "YYYY年MM月DD日 HH时mm分");
        assert!(out.contains('年') && out.contains('月') && out.contains('日'));
        assert!(out.starts_with("1970"));
    }

    #[test]
    fn format_time_literal_passthrough() {
        let t = std::time::UNIX_EPOCH;
        let out = format_time(t, "at HH:mm");
        assert!(out.starts_with("at "));
        assert!(out.len() > 4);
    }

    #[test]
    fn split_frontmatter_basic() {
        let content = "---\ntitle: Hello\ndate: 2026-01-01\n---\n\n# Body\nSome text\n";
        let (fm, body) = split_frontmatter(content);
        assert_eq!(fm, "title: Hello\ndate: 2026-01-01");
        assert_eq!(body, "# Body\nSome text\n");
    }

    #[test]
    fn split_frontmatter_none() {
        let content = "# No frontmatter\nJust text";
        let (fm, body) = split_frontmatter(content);
        assert_eq!(fm, "");
        assert_eq!(body, content);
    }

    #[test]
    fn split_frontmatter_crlf() {
        let content = "---\r\ntitle: Test\r\n---\r\nBody here";
        let (fm, body) = split_frontmatter(content);
        assert_eq!(fm, "title: Test");
        assert_eq!(body, "Body here");
    }

    #[test]
    fn parse_simple_frontmatter_basic() {
        let fm = "title: My Note\ntags: tag1 tag2\ncount: 42";
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].key, "title");
        assert_eq!(entries[0].value, "My Note");
        assert_eq!(entries[1].key, "tags");
        assert_eq!(entries[1].value, "tag1 tag2");
        assert_eq!(entries[2].key, "count");
        assert_eq!(entries[2].value, "42");
    }

    #[test]
    fn parse_simple_frontmatter_quoted() {
        let fm = r#"title: "Hello World"
        author: 'Jane Doe'"#;
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].value, "Hello World");
        assert_eq!(entries[1].value, "Jane Doe");
    }

    #[test]
    fn parse_simple_frontmatter_skips_empty() {
        let fm = "\n\n# comment\ntitle: Test\n\n  \ntags: x";
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].key, "title");
        assert_eq!(entries[1].key, "tags");
    }

    #[test]
    fn civil_from_days_known_date() {
        // 2026-07-10 = days since epoch
        let unix_epoch_days = 0;
        let (y, m, d) = civil_from_days(unix_epoch_days);
        assert_eq!((y, m, d), (1970, 1, 1));
    }
}
