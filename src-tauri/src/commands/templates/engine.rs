use crate::session::VaultSession;

/// Minimal frontmatter extraction: `---\n...\n---`.
/// Returns `(frontmatter_raw, body)` where frontmatter_raw excludes the
/// delimiter lines. Returns empty string + full body if no frontmatter.
pub(crate) fn split_frontmatter(content: &str) -> (&str, &str) {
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
pub(crate) fn parse_simple_frontmatter(
    fm: &str,
) -> Vec<crate::commands::templates::TemplateFrontmatterEntry> {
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
            entries.push(crate::commands::templates::TemplateFrontmatterEntry { key, value: val });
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
    let (date, hms) = crate::periodic_notes::now_local_date_hms();
    substitute_template_vars_for_date(content, title, date, hms, date_format, time_format, 1)
}

/// Substitute template variables using an explicit date/time and first day of week.
pub fn substitute_template_vars_for_date(
    content: &str,
    title: &str,
    date: crate::periodic_notes::CivilDate,
    hms: (u32, u32, u32),
    date_format: &str,
    time_format: &str,
    first_day: u32,
) -> String {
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
                    out.push_str(&crate::periodic_notes::format_datetime(
                        date, hms, fmt, first_day,
                    ));
                } else if var_lower == "time" {
                    let fmt = var_fmt.unwrap_or(time_format);
                    out.push_str(&crate::periodic_notes::format_datetime(
                        date, hms, fmt, first_day,
                    ));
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

/// Substitute Note Composer template variables (`{{fromTitle}}`, `{{newTitle}}`,
/// `{{date}}`/`{{date:FORMAT}}`, `{{time}}`/`{{time:FORMAT}}`, `{{content}}`).
/// If the template omits `{{content}}`, `\n\n{{content}}` is appended.
/// Replaces `{{content}}` LAST so literal `{{...}}` inside the note body is
/// never double-expanded.
pub fn substitute_composer_template(
    template: &str,
    content: &str,
    from_title: &str,
    new_title: &str,
    date_format: &str,
    time_format: &str,
    local_ymd_hms: Option<(i64, u32, u32, u32, u32, u32)>,
) -> String {
    let mut tpl = template.to_owned();
    let has_content_var = tpl.to_ascii_lowercase().contains("{{content}}");
    if !has_content_var {
        if !tpl.ends_with('\n') {
            tpl.push('\n');
        }
        tpl.push_str("\n{{content}}");
    }

    let now = std::time::SystemTime::now();
    let (year, month, day, hours, minutes, seconds) = local_ymd_hms.unwrap_or_else(|| {
        let dur = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let secs = dur.as_secs();
        let days = (secs / 86400) as i64;
        let tod = (secs % 86400) as u32;
        let (y, m, d) = civil_from_days(days);
        (y, m, d, tod / 3600, (tod % 3600) / 60, tod % 60)
    });

    let mut out = String::with_capacity(tpl.len() + content.len() + 32);
    let bytes = tpl.as_bytes();
    let len = bytes.len();
    let mut i = 0;

    while i < len {
        if i + 1 < len && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i;
            i += 2;
            let var_start = i;
            while i + 1 < len && !(bytes[i] == b'}' && bytes[i + 1] == b'}') {
                i += 1;
            }
            if i + 1 < len {
                let var_content = &tpl[var_start..i];
                i += 2;
                let (var_name, var_fmt) = match var_content.find(':') {
                    Some(colon) => (&var_content[..colon], Some(&var_content[colon + 1..])),
                    None => (var_content, None),
                };
                match var_name.trim().to_ascii_lowercase().as_str() {
                    "content" => out.push_str(content),
                    "fromtitle" => out.push_str(from_title),
                    "newtitle" => out.push_str(new_title),
                    "date" => out.push_str(&format_tokens(
                        year,
                        month,
                        day,
                        hours,
                        minutes,
                        seconds,
                        var_fmt.unwrap_or(date_format),
                    )),
                    "time" => out.push_str(&format_tokens(
                        year,
                        month,
                        day,
                        hours,
                        minutes,
                        seconds,
                        var_fmt.unwrap_or(time_format),
                    )),
                    _ => out.push_str(&tpl[start..i]),
                }
                continue;
            }
            out.push_str(&tpl[start..]);
            break;
        }
        let c = tpl[i..].chars().next().unwrap_or('\0');
        out.push(c);
        i += c.len_utf8();
    }
    out
}

/// Format a `SystemTime` according to a strftime-like format string.
#[cfg(test)]
fn format_time(t: std::time::SystemTime, fmt: &str) -> String {
    let dur = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let secs = dur.as_secs();
    let days = (secs / 86400) as i64;
    let time_of_day = (secs % 86400) as u32;
    let (year, month, day) = civil_from_days(days);
    format_tokens(
        year,
        month,
        day,
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60,
        fmt,
    )
}

fn format_tokens(
    year: i64,
    month: u32,
    day: u32,
    hours: u32,
    minutes: u32,
    seconds: u32,
    fmt: &str,
) -> String {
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
pub(crate) fn template_config(state: &VaultSession) -> (String, String, String) {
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
        let d = crate::periodic_notes::CivilDate::civil_from_days(0);
        assert_eq!((d.year, d.month, d.day), (1970, 1, 1));
    }

    #[test]
    fn substitute_for_explicit_date_and_week_tokens() {
        let d = crate::periodic_notes::CivilDate::new(2026, 12, 9).unwrap();
        let out = substitute_template_vars_for_date(
            "# {{title}} ({{date:GGGG-[W]WW}}, Q{{date:Q}}) at {{time}}",
            "2026-W50",
            d,
            (9, 15, 0),
            "YYYY-MM-DD",
            "HH:mm",
            1,
        );
        assert_eq!(out, "# 2026-W50 (2026-W50, Q4) at 09:15");
    }

    #[test]
    fn composer_template_does_not_reexpand_content_braces() {
        let out = substitute_composer_template(
            "From [[{{fromTitle}}]] -> [[{{newTitle}}]] on {{date:YYYY-MM-DD}}\n\n{{content}}",
            "Body with {{fromTitle}} literal",
            "Source",
            "Target",
            "YYYY-MM-DD",
            "HH:mm",
            Some((2026, 12, 10, 9, 30, 0)),
        );
        assert_eq!(
            out,
            "From [[Source]] -> [[Target]] on 2026-12-10\n\nBody with {{fromTitle}} literal"
        );
    }

    #[test]
    fn composer_template_appends_content_when_missing() {
        let out = substitute_composer_template(
            "# Header",
            "Hello",
            "A",
            "B",
            "YYYY-MM-DD",
            "HH:mm",
            Some((2026, 12, 10, 9, 30, 0)),
        );
        assert_eq!(out, "# Header\n\nHello");
    }
}
