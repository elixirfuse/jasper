//! Set or remove ONE top-level frontmatter key in a note's text, leaving every
//! other byte of the document untouched. Backs the Bases Kanban drag-and-drop
//! "move card to another column" write (the card's group property gets the
//! target column's value).
//!
//! Text-surgical on purpose: re-serializing the whole frontmatter through a
//! YAML model would reorder keys, drop comments, and reformat values the user
//! wrote by hand. Fence detection mirrors
//! [`crate::parse::extract_frontmatter`] (leading whitespace skipped, a line
//! that is exactly `---` opens, `---` or `...` closes) so a key written here is
//! a key the metadata cache reads back.

use crate::parse::strip_bom;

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

/// A line that closes the frontmatter.
fn is_close(line: &str) -> bool {
    matches!(bare(line), "---" | "...")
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

/// Where the value whose first line is `lines[key]` ends. Blank lines and
/// comments belong to it only when it goes on after them: a block text may hold
/// empty lines, and leaving its tail behind breaks the whole frontmatter.
pub(crate) fn value_end(lines: &[&str], key: usize, close: usize) -> usize {
    let mut end = key + 1;
    for (i, line) in lines.iter().enumerate().take(close).skip(key + 1) {
        if is_continuation(line) {
            end = i + 1;
        } else if !(bare(line).is_empty() || line.starts_with('#')) {
            break;
        }
    }
    end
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
    put_lines(content, key, new_line)
}

/// The line ending `content` uses.
fn eol_of(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

/// [`set_frontmatter_value`] with the finished text of the key: one or more
/// lines, already checked, without the last line ending.
fn put_lines(content: &str, key: &str, new_line: Option<String>) -> Result<String, String> {
    let eol = eol_of(content);

    let text = strip_bom(content);
    let bom = &content[..content.len() - text.len()];
    let lead = content.len() - text.trim_start().len();
    let (prefix, body) = content.split_at(lead);
    let lines: Vec<&str> = body.split_inclusive('\n').collect();

    let has_open = lines.first().is_some_and(|l| bare(l) == "---");
    if !has_open {
        return Ok(match new_line {
            Some(l) => format!("{bom}---{eol}{l}{eol}---{eol}{text}"),
            None => content.to_string(),
        });
    }
    let close = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, l)| is_close(l))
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
            i = value_end(&lines, i, close);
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

/// Lowercased top-level keys of `content`'s frontmatter (same fence rules as
/// [`set_frontmatter_value`]). Errors on an unterminated block.
fn frontmatter_keys(content: &str) -> Result<Vec<String>, String> {
    let text = strip_bom(content).trim_start();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if !lines.first().is_some_and(|l| bare(l) == "---") {
        return Ok(Vec::new());
    }
    let close = lines
        .iter()
        .skip(1)
        .position(|l| is_close(l))
        .ok_or_else(|| "frontmatter has no closing '---' fence".to_string())?
        + 1;
    Ok(lines[1..close]
        .iter()
        .filter_map(|l| line_key(l))
        .map(str::to_lowercase)
        .collect())
}

/// Is `value` a complete quoted text or flow collection (a comment may follow),
/// so that it can stand after `key: ` as it is? A half-typed one (`"`,
/// `[draft] title`, `[a, "b]`, `[#a, #b]`) would break the YAML of the whole
/// note.
fn is_closed_value(value: &str) -> bool {
    if !value.starts_with(['"', '\'', '[', '{']) {
        return false;
    }
    // Brackets still to come, and the quote we are in.
    let mut open: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    // Does an item start here, and does the text before end in a space?
    let (mut at_start, mut after_space) = (true, false);
    let mut chars = value.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if q == '"' && c == '\\' {
                chars.next();
            } else if c == q {
                if q == '\'' && chars.next_if(|n| n.1 == '\'').is_some() {
                    continue;
                }
                quote = None;
            }
        } else {
            match c {
                '[' => open.push(']'),
                '{' => open.push('}'),
                ']' | '}' if open.pop() != Some(c) => return false,
                '"' | '\'' if at_start => quote = Some(c),
                '#' if after_space => return false,
                '#' | '&' | '*' | '!' | '|' | '>' | '%' | '@' | '`' if at_start => return false,
                _ => {}
            }
            after_space = c.is_whitespace();
            at_start = matches!(c, '[' | '{' | ',' | ':') || (at_start && after_space);
        }
        if quote.is_none() && open.is_empty() {
            let rest = &value[i + c.len_utf8()..];
            return rest.is_empty()
                || (rest.starts_with([' ', '\t']) && rest.trim_start().starts_with('#'));
        }
    }
    false
}

/// Check one template entry (a key's line and the lines that continue its
/// value) and return its key and the text to write. Entries come back from the
/// page and start in a synced template, so an entry must hold one key only.
fn checked_entry(raw: &str, eol: &str) -> Result<(String, String), String> {
    let lines: Vec<&str> = raw.lines().collect();
    let first = lines.first().copied().unwrap_or("");
    let key = line_key(first).ok_or("template entry has no key")?;
    validate_key(key)?;
    if value_end(&lines, 0, lines.len()) != lines.len() {
        return Err(format!("template entry '{key}' holds more than one key"));
    }
    if lines
        .iter()
        .any(|l| l.chars().any(|c| c.is_control() && c != '\t'))
    {
        return Err(format!("template entry '{key}' has a control character"));
    }
    let (name, value) = first.split_once(':').unwrap_or((first, ""));
    let (name, value) = (name.trim(), value.trim());
    let mut text = if value.is_empty() {
        format!("{name}:")
    } else if lines.len() > 1 || is_closed_value(value) {
        format!("{name}: {value}")
    } else {
        format!("{name}: {}", format_scalar(value)?)
    };
    for line in &lines[1..] {
        text.push_str(eol);
        text.push_str(line);
    }
    Ok((key.to_string(), text))
}

/// Add each template entry whose key is not already a top-level frontmatter
/// key (case-insensitive, like Obsidian properties). An entry is the YAML of
/// one key as the template has it, so lists and nested maps arrive whole.
/// Existing keys are never overwritten: template values are defaults. Entries
/// that fail [`checked_entry`] are skipped rather than written, since template
/// frontmatter is synced, untrusted input. Returns `None` when nothing was
/// added.
pub fn add_missing_frontmatter_keys(
    content: &str,
    entries: &[String],
) -> Result<Option<String>, String> {
    let mut present = frontmatter_keys(content)?;
    let eol = eol_of(content);
    let mut out = content.to_string();
    let mut changed = false;
    for raw in entries {
        let Ok((key, text)) = checked_entry(raw, eol) else {
            continue;
        };
        let lower = key.to_lowercase();
        if present.contains(&lower) {
            continue;
        }
        if let Ok(next) = put_lines(&out, &key, Some(text)) {
            out = next;
            present.push(lower);
            changed = true;
        }
    }
    Ok(changed.then_some(out))
}

#[cfg(test)]
mod tests {
    use super::set_frontmatter_value as set;
    use super::{add_missing_frontmatter_keys, set_frontmatter_value};
    use crate::parse::extract_frontmatter;

    /// Windows editors start a file with a byte order mark. Taken for text, it
    /// hid the block, and an edit put a second one above it.
    #[test]
    fn a_byte_order_mark_stays_first_and_hides_nothing() {
        let note = "\u{feff}---\na: 1\n---\nbody\n";
        let set = |key, value| set_frontmatter_value(note, key, value).unwrap();
        assert_eq!(set("a", Some("2")), "\u{feff}---\na: 2\n---\nbody\n");
        assert_eq!(set("b", Some("2")), "\u{feff}---\na: 1\nb: 2\n---\nbody\n");
        assert_eq!(set("a", None), "\u{feff}---\n---\nbody\n");
        let bare = set_frontmatter_value("\u{feff}body\n", "a", Some("1")).unwrap();
        assert_eq!(bare, "\u{feff}---\na: 1\n---\nbody\n");
        let lines = ["a: 9".to_owned(), "c: 3".to_owned()];
        assert_eq!(
            add_missing_frontmatter_keys(note, &lines).unwrap().unwrap(),
            "\u{feff}---\na: 1\nc: 3\n---\nbody\n"
        );
    }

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
    fn replaces_a_whole_value_with_blank_lines_in_it() {
        let src = "---\nstatus: |\n  one\n\n  two\n\nother: 1\n---\n";
        assert_eq!(
            set(src, "status", Some("done")).unwrap(),
            "---\nstatus: done\n\nother: 1\n---\n"
        );
        let list = "---\nstatus:\n  - a\n# note\n  - b\n# keep\nother: 1\n---\n";
        assert_eq!(
            set(list, "status", None).unwrap(),
            "---\n# keep\nother: 1\n---\n"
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

    #[test]
    fn dots_close_the_block_so_a_set_stays_out_of_the_body() {
        let src = "---\ntitle: x\n...\nBody: text\n---\nq\n";
        assert_eq!(
            set(src, "k", Some("v")).unwrap(),
            "---\ntitle: x\nk: v\n...\nBody: text\n---\nq\n"
        );
        assert_eq!(set(src, "Body", None).unwrap(), src);
        let add = super::add_missing_frontmatter_keys;
        assert_eq!(
            add(src, &e(&["body: new"])).unwrap().unwrap(),
            "---\ntitle: x\nbody: new\n...\nBody: text\n---\nq\n"
        );
    }

    fn e(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn add_missing_keys_keeps_lists_maps_and_block_text() {
        use super::add_missing_frontmatter_keys as add;
        let entries = e(&[
            "tags:\n  - meeting\n  - 'a b'",
            "people: [a, b]",
            "cover:\n  title: z\n\n  by: q",
            "note: \"a: \\\"b\\\"\"",
            "empty:",
        ]);
        let want = "tags:\n  - meeting\n  - 'a b'\npeople: [a, b]\ncover:\n  title: z\n\n  \
                    by: q\nnote: \"a: \\\"b\\\"\"\nempty:\n";
        assert_eq!(
            add("---\na: 1\n---\nx", &entries).unwrap().unwrap(),
            format!("---\na: 1\n{want}---\nx")
        );
        assert_eq!(
            add("---\r\na: 1\r\n---\r\nx", &entries).unwrap().unwrap(),
            format!("---\na: 1\n{want}---\nx").replace('\n', "\r\n")
        );
    }

    /// A value goes in as written only when it cannot break the note's YAML;
    /// otherwise it becomes a quoted text.
    #[test]
    fn add_missing_keys_quotes_values_that_do_not_close() {
        use super::add_missing_frontmatter_keys as add;
        for (value, as_written) in [
            ("[a, b] # pick one", true),
            ("[\"a]\", 'it''s', don't]", true),
            ("[[Note]]", true),
            ("{a: [1, 2], b: \"}\"}", true),
            ("\"a \\\" b\" # why", true),
            ("[a, \"b]", false),
            ("[a}", false),
            ("[#a, #b]", false),
            ("[a, *b]", false),
            ("[a] b", false),
            ("'it's'", false),
            ("-", false),
        ] {
            let out = add("x", &e(&[&format!("k: {value}")])).unwrap().unwrap();
            let kept = out == format!("---\nk: {value}\n---\nx");
            assert_eq!(kept, as_written, "{value} gave {out}");
        }
    }

    #[test]
    fn add_missing_keys_refuses_entries_that_reach_past_their_key() {
        use super::add_missing_frontmatter_keys as add;
        for bad in [
            "",
            "no key",
            "  a: indented",
            "a:\n  - x\nb: 2",
            "a:\n---",
            "a: 1\n---\n# body",
            "a:\n...",
            "a:\n  - x\u{7}",
            "a: |\n  x\ry: 1",
        ] {
            assert_eq!(add("body", &e(&[bad])).unwrap(), None, "{bad:?}");
        }
    }

    #[test]
    fn add_missing_keys_is_additive_and_case_insensitive() {
        use super::add_missing_frontmatter_keys as add;
        let src = "---\nTitle: Mine\n---\nbody\n";
        let out = add(src, &e(&["title: T", "status: todo"]))
            .unwrap()
            .unwrap();
        assert_eq!(out, "---\nTitle: Mine\nstatus: todo\n---\nbody\n");
        assert_eq!(add(&out, &e(&["STATUS: x"])).unwrap(), None);
    }

    #[test]
    fn add_missing_keys_prepends_quotes_and_skips_hostile_entries() {
        use super::add_missing_frontmatter_keys as add;
        let out = add(
            "body\n",
            &e(&[
                "a\nb: x",
                "ok: v\ninjected: 1",
                "note: a: b",
                "note: dup",
                "half: \"",
                "title: [draft] x",
            ]),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            out,
            "---\nnote: 'a: b'\nhalf: '\"'\ntitle: '[draft] x'\n---\nbody\n"
        );
        let fm = extract_frontmatter(&out).unwrap();
        assert_eq!(fm.get("note").map(String::as_str), Some("a: b"));
        assert!(!out.contains("injected"));
    }

    #[test]
    fn add_missing_keys_crlf_and_unterminated() {
        use super::add_missing_frontmatter_keys as add;
        let out = add("---\r\na: 1\r\n---\r\nx", &e(&["b: 2"]))
            .unwrap()
            .unwrap();
        assert_eq!(out, "---\r\na: 1\r\nb: 2\r\n---\r\nx");
        assert!(add("---\na: 1\nbody", &e(&["b: 2"])).is_err());
        assert_eq!(add("x", &[]).unwrap(), None);
    }
}
