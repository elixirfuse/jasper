//! Set or remove ONE top-level frontmatter key in a note's text, leaving every
//! other byte of the document untouched. Backs the Bases Kanban drag-and-drop
//! "move card to another column" write (the card's group property gets the
//! target column's value).
//!
//! Text-surgical on purpose: re-serializing the whole frontmatter through a
//! YAML model would reorder keys, drop comments, and reformat values the user
//! wrote by hand. Fence detection mirrors
//! [`crate::parse::extract_frontmatter`] (leading whitespace skipped, a line
//! that is exactly `---` opens and closes) so a key written here is a key the
//! metadata cache reads back.

/// Characters that may not START a plain (unquoted) key: YAML indicators
/// that would change the line's meaning (list item, comment, flow
/// collection, anchor/alias/tag, quoting, block scalar).
const KEY_BAD_FIRST: &[char] = &[
    '-', '?', '[', ']', '{', '}', '#', '&', '*', '!', '|', '>', '\'', '"', '%', '@', '`', ',',
];

/// Validate a property key. Keys come from a `.base` file's `groupBy`
/// (untrusted, synced input), so a key must not be able to smuggle extra
/// YAML structure into the note: no `:` (would split the key), no control
/// characters (a newline would inject a second key), no leading indicator.
fn validate_key(key: &str) -> Result<(), String> {
    if key.is_empty() || key.trim() != key {
        return Err("property key must be non-empty with no surrounding whitespace".into());
    }
    if key.starts_with(KEY_BAD_FIRST) {
        return Err(format!("property key '{key}' starts with a YAML indicator"));
    }
    if key.chars().any(|c| c == ':' || c.is_control()) {
        return Err(format!(
            "property key '{key}' contains ':' or a control character"
        ));
    }
    Ok(())
}

/// Render `value` as a single-line YAML scalar. Plain when unambiguous,
/// otherwise quoted. Control characters are
/// rejected (a newline would inject extra frontmatter keys).
fn format_scalar(value: &str) -> Result<String, String> {
    if value.chars().any(char::is_control) {
        return Err("property value contains a control character".into());
    }
    let needs_quotes = value.is_empty()
        || value.trim() != value
        || value.starts_with(KEY_BAD_FIRST)
        || value.starts_with(':')
        || value.ends_with([':', '"', '\''])
        || value.contains(": ")
        || value.contains(" #");
    if !needs_quotes {
        return Ok(value.to_string());
    }
    // Prefer single quotes: YAML single-quoted scalars have no backslash
    // escapes, so the metadata cache's one-layer quote strip
    // (`extract_frontmatter`) reads the exact value back. Fall back to
    // double quotes only when the value itself contains a `'`.
    if !value.contains('\'') {
        return Ok(format!("'{value}'"));
    }
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    Ok(format!("\"{escaped}\""))
}

/// Strip the line terminator (`\n` or `\r\n`) from a `split_inclusive` line.
fn bare(line: &str) -> &str {
    line.trim_end_matches('\n').trim_end_matches('\r')
}

/// The key a top-level `key: value` line defines, if it is one (unindented,
/// not a list item/comment). Quoted keys are unquoted for comparison.
fn line_key(line: &str) -> Option<&str> {
    let b = bare(line);
    if b.starts_with([' ', '\t', '-', '#']) {
        return None;
    }
    let (k, _) = b.split_once(':')?;
    let k = k.trim();
    let k = k
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .or_else(|| k.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
        .unwrap_or(k);
    Some(k)
}

/// A line that continues the previous key's value: indented, or a
/// zero-indent block-sequence item (`- x`, valid YAML for a key's list).
fn is_continuation(line: &str) -> bool {
    let b = bare(line);
    !b.is_empty() && (b.starts_with([' ', '\t']) || b == "-" || b.starts_with("- "))
}

/// Set (`Some`) or remove (`None`) top-level frontmatter `key` in `content`.
///
/// - Existing key: its line plus any continuation lines (a block list or
///   nested map) are replaced by one `key: value` line, or removed.
/// - Missing key: appended just before the closing fence.
/// - No frontmatter: a new block is prepended (removal is a no-op).
/// - An opening fence with no closing fence is an error rather than a guess
///   (prepending would corrupt the half-written block).
///
/// Line endings follow the document (`\r\n` if it contains any).
pub fn set_frontmatter_value(
    content: &str,
    key: &str,
    value: Option<&str>,
) -> Result<String, String> {
    validate_key(key)?;
    let new_line = match value {
        Some(v) => Some(format!("{key}: {}", format_scalar(v)?)),
        None => None,
    };
    let eol = if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };

    let lead = content.len() - content.trim_start().len();
    let (prefix, body) = content.split_at(lead);
    let lines: Vec<&str> = body.split_inclusive('\n').collect();

    let has_open = lines.first().is_some_and(|l| bare(l) == "---");
    if !has_open {
        return Ok(match new_line {
            Some(l) => format!("---{eol}{l}{eol}---{eol}{content}"),
            None => content.to_string(),
        });
    }
    let close = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, l)| bare(l) == "---")
        .map(|(i, _)| i)
        .ok_or_else(|| "frontmatter has no closing '---' fence".to_string())?;

    let mut out = String::with_capacity(content.len() + 32);
    out.push_str(prefix);
    out.push_str(lines[0]);
    let mut i = 1;
    let mut written = false;
    while i < close {
        if !written && line_key(lines[i]) == Some(key) {
            if let Some(l) = &new_line {
                out.push_str(l);
                out.push_str(eol);
            }
            written = true;
            i += 1;
            while i < close && is_continuation(lines[i]) {
                i += 1;
            }
            continue;
        }
        out.push_str(lines[i]);
        i += 1;
    }
    if !written {
        if let Some(l) = &new_line {
            // The line before the fence always ends in a newline (it was
            // split_inclusive'd and the fence follows it), so append directly.
            out.push_str(l);
            out.push_str(eol);
        }
    }
    for l in &lines[close..] {
        out.push_str(l);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::set_frontmatter_value as set;
    use crate::parse::extract_frontmatter;

    #[test]
    fn replaces_existing_key_preserving_everything_else() {
        let src = "---\ntitle: A\n# keep me\nstatus: todo\nrank: 2\n---\nbody status: x\n";
        let out = set(src, "status", Some("done")).unwrap();
        assert_eq!(
            out,
            "---\ntitle: A\n# keep me\nstatus: done\nrank: 2\n---\nbody status: x\n"
        );
    }

    #[test]
    fn replaces_block_list_value_with_scalar() {
        let src = "---\nstatus:\n  - a\n  - b\nother: 1\n---\n";
        assert_eq!(
            set(src, "status", Some("done")).unwrap(),
            "---\nstatus: done\nother: 1\n---\n"
        );
        let src0 = "---\nstatus:\n- a\nother: 1\n---\n";
        assert_eq!(
            set(src0, "status", Some("x")).unwrap(),
            "---\nstatus: x\nother: 1\n---\n"
        );
    }

    #[test]
    fn appends_missing_key_and_creates_block() {
        assert_eq!(
            set("---\na: 1\n---\nbody\n", "status", Some("todo")).unwrap(),
            "---\na: 1\nstatus: todo\n---\nbody\n"
        );
        assert_eq!(
            set("body\n", "status", Some("todo")).unwrap(),
            "---\nstatus: todo\n---\nbody\n"
        );
        assert_eq!(
            set("---\n---\n", "s", Some("v")).unwrap(),
            "---\ns: v\n---\n"
        );
    }

    #[test]
    fn removes_key_and_is_noop_without_frontmatter() {
        let src = "---\na: 1\nstatus: todo\nb: 2\n---\n";
        assert_eq!(set(src, "status", None).unwrap(), "---\na: 1\nb: 2\n---\n");
        assert_eq!(set("plain\n", "status", None).unwrap(), "plain\n");
    }

    #[test]
    fn preserves_crlf_and_quoted_keys() {
        let src = "---\r\n\"status\": todo\r\n---\r\nbody\r\n";
        assert_eq!(
            set(src, "status", Some("done")).unwrap(),
            "---\r\nstatus: done\r\n---\r\nbody\r\n"
        );
    }

    #[test]
    fn rejects_unterminated_frontmatter_and_injection() {
        assert!(set("---\na: 1\nbody\n", "a", Some("2")).is_err());
        assert!(set("x", "a\nb", Some("v")).is_err());
        assert!(set("x", "a:b", Some("v")).is_err());
        assert!(set("x", "- a", Some("v")).is_err());
        assert!(set("x", "", Some("v")).is_err());
        assert!(set("x", "a", Some("v\ninjected: 1")).is_err());
    }

    #[test]
    fn written_values_round_trip_through_the_metadata_parser() {
        for v in [
            "done",
            "In progress",
            "a: b",
            "#tag",
            "",
            "say \"hi\"",
            "x #y",
            "it's: x",
        ] {
            let out = set("---\nother: 1\n---\n", "status", Some(v)).unwrap();
            let fm = extract_frontmatter(&out).expect("frontmatter parses");
            assert_eq!(fm.get("other").map(String::as_str), Some("1"), "{out}");
            assert_eq!(fm.get("status").map(String::as_str), Some(v), "{out}");
        }
        let out = set("---\n---\n", "status", Some("In progress")).unwrap();
        let fm = extract_frontmatter(&out).unwrap();
        assert_eq!(fm.get("status").map(String::as_str), Some("In progress"));
    }
}
