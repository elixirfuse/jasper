use crate::session::VaultSession;

/// Split a template into `(frontmatter, body)`, the frontmatter without its
/// fence lines and the body without the blank lines before it. Leading blank
/// lines are skipped. Returns `("", content)` if there is no frontmatter.
pub(crate) fn split_frontmatter(content: &str) -> (&str, &str) {
    const NEWLINE_CHARS: &[char] = &['\r', '\n'];
    let trimmed = content.trim_start_matches(NEWLINE_CHARS);
    let body = crate::parse::skip_frontmatter(trimmed);
    if body.len() == trimmed.len() {
        return ("", content);
    }
    // Drop the opening line, then the closing one (`---` or `...`).
    let block = &trimmed[..trimmed.len() - body.len()];
    let block = block.split_once('\n').map_or("", |(_, rest)| rest);
    let block = block.trim_end_matches(NEWLINE_CHARS);
    let fm = &block[..block.len().saturating_sub(3)];
    (
        fm.trim_end_matches(NEWLINE_CHARS),
        body.trim_start_matches(NEWLINE_CHARS),
    )
}

/// Split template frontmatter into one entry per top-level key: its line and
/// the lines that continue its value, as written.
pub(crate) fn parse_simple_frontmatter(
    fm: &str,
) -> Vec<crate::commands::templates::TemplateFrontmatterEntry> {
    let lines: Vec<&str> = fm.lines().collect();
    let mut entries = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if lines[i].starts_with([' ', '\t', '-', '#']) || !lines[i].contains(':') {
            i += 1;
            continue;
        }
        let end = crate::bases::frontmatter_set::value_end(&lines, i, lines.len());
        entries.push(crate::commands::templates::TemplateFrontmatterEntry {
            // A line of spaces counts as a continuation; not as the last one.
            raw: lines[i..end].join("\n").trim_end().to_owned(),
        });
        i = end;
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
                    out.push_str(&crate::periodic_notes::format_template_datetime(
                        date, hms, fmt, first_day,
                    ));
                } else if var_lower == "time" {
                    let fmt = var_fmt.unwrap_or(time_format);
                    out.push_str(&crate::periodic_notes::format_template_datetime(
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

    let (date, hms) = local_ymd_hms
        .and_then(|(y, mo, d, h, mi, s)| {
            let date = crate::periodic_notes::CivilDate::new(i32::try_from(y).ok()?, mo, d)?;
            Some((date, (h, mi, s)))
        })
        .unwrap_or_else(crate::periodic_notes::now_utc_date_hms);
    let format = |fmt: &str| crate::periodic_notes::format_template_datetime(date, hms, fmt, 1);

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
                    "date" => out.push_str(&format(var_fmt.unwrap_or(date_format))),
                    "time" => out.push_str(&format(var_fmt.unwrap_or(time_format))),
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

    /// Format 1970-01-01 at `hms` the way a template does.
    fn format_time(hms: (u32, u32, u32), fmt: &str) -> String {
        let date = crate::periodic_notes::CivilDate::civil_from_days(0);
        crate::periodic_notes::format_template_datetime(date, hms, fmt, 1)
    }

    #[test]
    fn format_time_tokens() {
        let t = (13, 45, 30);
        // Just check tokens don't panic and produce non-empty output
        let fmt = "YYYY-MM-DD HH:mm:ss";
        let out = format_time(t, fmt);
        assert_eq!(out.len(), 19); // "YYYY-MM-DD HH:mm:ss" → 19 chars
        assert!(out.chars().nth(4) == Some('-'));
        assert!(out.chars().nth(7) == Some('-'));
    }

    #[test]
    fn format_time_non_ascii_does_not_panic() {
        let t = (0, 0, 0);
        // Multi-byte chars before/around ASCII tokens must not byte-slice-panic.
        let out = format_time(t, "YYYY年MM月DD日 HH时mm分");
        assert!(out.contains('年') && out.contains('月') && out.contains('日'));
        assert!(out.starts_with("1970"));
    }

    #[test]
    fn format_time_literal_passthrough() {
        // `a` is a token (am/pm), so a word needs the brackets, as in Obsidian.
        assert_eq!(format_time((9, 5, 0), "[at] HH:mm"), "at 09:05");
        assert_eq!(format_time((9, 5, 0), "HH:mm / x"), "09:05 / x");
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
    fn split_frontmatter_needs_whole_fence_lines() {
        // An empty block, with a rule further down.
        let empty = "---\n---\nintro\n---\nrest";
        assert_eq!(split_frontmatter(empty), ("", "intro\n---\nrest"));
        let four = "---\na: 1\n---- not\nb: 2\n---\nbody";
        assert_eq!(split_frontmatter(four), ("a: 1\n---- not\nb: 2", "body"));
        assert_eq!(split_frontmatter("----\na: 1\n---\nx").0, "");
        assert_eq!(
            split_frontmatter("\r\n---\r\na: 1\r\nb: 2\r\n...\r\n\r\nbody"),
            ("a: 1\r\nb: 2", "body")
        );
        assert_eq!(split_frontmatter("---\na: 1\n---"), ("a: 1", ""));
    }

    /// What inserting `template` into a note with text adds to its frontmatter.
    fn merged(template: &str) -> Option<String> {
        let (fm, _) = split_frontmatter(template);
        let raws: Vec<String> = parse_simple_frontmatter(fm)
            .into_iter()
            .map(|e| e.raw)
            .collect();
        crate::bases::frontmatter_set::add_missing_frontmatter_keys("text\n", &raws).unwrap()
    }

    #[test]
    fn template_lists_and_maps_reach_the_note_whole() {
        let fm = "tags:\n  - meeting\n  - work\npeople: [a, b]\ncover:\n  title: z\n\
                  nums:\n- 1\n- 2\nlast: \"x\"";
        assert_eq!(
            merged(&format!("---\n{fm}\n---\nbody\n")).unwrap(),
            format!("---\n{fm}\n---\ntext\n")
        );
        assert_eq!(
            merged("---\r\ntags:\r\n  - a\r\n---\r\nbody").unwrap(),
            "---\ntags:\n  - a\n---\ntext\n"
        );
    }

    #[test]
    fn half_typed_quotes_do_not_panic_or_break_the_note() {
        assert_eq!(
            merged("---\ntitle: \"\nb: '\nc: 1\n---\n").unwrap(),
            "---\ntitle: '\"'\nb: \"'\"\nc: 1\n---\ntext\n"
        );
    }

    #[test]
    fn parse_simple_frontmatter_basic() {
        let fm = "title: My Note\ntags: tag1 tag2\ncount: 42";
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].raw, "title: My Note");
        assert_eq!(entries[1].raw, "tags: tag1 tag2");
        assert_eq!(entries[2].raw, "count: 42");
    }

    #[test]
    fn parse_simple_frontmatter_quoted() {
        let fm = "title: \"Hello World\"\nauthor: 'Jane Doe'";
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].raw, "title: \"Hello World\"");
        assert_eq!(entries[1].raw, "author: 'Jane Doe'");
    }

    #[test]
    fn parse_simple_frontmatter_skips_empty() {
        let fm = "\n\n# comment\ntitle: Test\n\n  \ntags: x";
        let entries = parse_simple_frontmatter(fm);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].raw, "title: Test");
        assert_eq!(entries[1].raw, "tags: x");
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
    fn templates_know_twelve_hour_time_and_ordinals() {
        let at = |day: u32, hms: (u32, u32, u32), tpl: &str| {
            let d = crate::periodic_notes::CivilDate::new(2026, 12, day).unwrap();
            substitute_template_vars_for_date(tpl, "t", d, hms, "YYYY-MM-DD", "HH:mm", 1)
        };
        assert_eq!(at(1, (0, 5, 0), "{{time:h:mm A}}"), "12:05 AM");
        assert_eq!(at(1, (14, 47, 0), "{{time:h:mm A}}"), "2:47 PM");
        assert_eq!(at(1, (14, 47, 0), "{{time:hh:mm a}}"), "02:47 pm");
        assert_eq!(at(1, (9, 5, 0), "{{time:H:mm}}"), "9:05");
        for (day, want) in [
            (1, "1st"),
            (2, "2nd"),
            (3, "3rd"),
            (11, "11th"),
            (23, "23rd"),
        ] {
            assert_eq!(
                at(day, (0, 0, 0), "{{date:MMMM Do, YYYY}}"),
                format!("December {want}, 2026")
            );
        }
        let composed = substitute_composer_template(
            "{{date:MMMM Do}} {{time:h:mm A}} {{content}}",
            "x",
            "A",
            "B",
            "YYYY-MM-DD",
            "HH:mm",
            Some((2026, 12, 22, 14, 47, 0)),
        );
        assert_eq!(composed, "December 22nd 2:47 PM x");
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
