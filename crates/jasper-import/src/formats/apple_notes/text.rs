//! JavaScript-string helpers the note conversion depends on.
//!
//! The reference converter's behavior is defined by a handful of JS regexes
//! (`String.prototype.split` with a capture group, lookahead-based tag
//! escaping, `substring` token windows). These helpers reproduce those
//! semantics exactly so the conversion output matches the reference
//! importer's, including its edge cases.

/// Whether `c` is whitespace in a JavaScript `\s` character class (which is
/// wider than Rust's `char::is_whitespace`).
pub(crate) fn js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'
            ..='\u{000d}'
                | '\u{0020}'
                | '\u{00a0}'
                | '\u{1680}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    ) || ('\u{2000}'..='\u{200a}').contains(&c)
}

/// JS `/\S/` test: does the fragment contain any non-whitespace?
pub(crate) fn has_nonspace(s: &str) -> bool {
    s.chars().any(|c| !js_whitespace(c))
}

/// Split a run's text the way the reference does: JS
/// `attrText.split(/(^\s+|(?:\s+)?\n(?:\s+)?|\s+$)/)` with the capture kept.
/// Pieces alternate text / separator, and empty strings are dropped by the
/// caller (`if (!fragment) continue`).
pub(crate) fn split_fragments(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut last = 0usize;
    let mut i = 0usize;
    while i < s.len() {
        let Some(c) = s[i..].chars().next() else {
            break;
        };
        if !js_whitespace(c) {
            i += c.len_utf8();
            continue;
        }
        let end = whitespace_run_end(s, i);
        if is_separator_run(s, i, end) {
            out.push(&s[last..i]);
            out.push(&s[i..end]);
            last = end;
        }
        i = end;
    }
    out.push(&s[last..]);
    out
}

fn whitespace_run_end(s: &str, i: usize) -> usize {
    let mut end = i;
    for (idx, c) in s[i..].char_indices() {
        if js_whitespace(c) {
            end = i + idx + c.len_utf8();
        } else {
            break;
        }
    }
    end
}

/// Whether the whitespace run `s[i..end]` matches the separator regex:
/// - at position 0, a leading whitespace run (`^\s+`),
/// - elsewhere, a whitespace run containing a newline (`(?:\s+)?\n(?:\s+)?`),
/// - elsewhere, a whitespace run reaching the end (`\s+$`).
fn is_separator_run(s: &str, i: usize, end: usize) -> bool {
    i == 0 || end == s.len() || s[i..end].contains('\n')
}

/// JS `String.prototype.replace(/([[\]])/g, '\\$1')`: escape brackets.
pub(crate) fn escape_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '[' || c == ']' {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// JS `String.prototype.replace(/(^|\s)#(?=[\w/-]*[A-Za-z_/-])/g, '$1\\#')`:
/// escape tag-shaped `#` text without changing C#, F#, or headings. A `#` is
/// escaped when it starts the fragment (or follows whitespace) and the word
/// run after it contains at least one letter, `_`, `/`, or `-` — so `#2024`
/// (digits only) is left alone.
pub(crate) fn escape_tag_hashes(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut idx = 0usize;
    while idx < chars.len() {
        let c = chars[idx];
        if c == '#'
            && (idx == 0 || js_whitespace(chars[idx - 1]))
            && tag_shape_after(&chars[idx + 1..])
        {
            out.push_str("\\#");
        } else {
            out.push(c);
        }
        idx += 1;
    }
    out
}

fn tag_shape_after(chars: &[char]) -> bool {
    let mut saw_wordish = false;
    for &c in chars {
        if c.is_alphanumeric() && c.is_ascii() || c == '_' || c == '/' || c == '-' {
            if c.is_ascii_alphabetic() || c == '_' || c == '/' || c == '-' {
                saw_wordish = true;
            }
        } else {
            break;
        }
    }
    saw_wordish
}

/// JS `/^https?:\/\/\S+$/` over one line.
pub(crate) fn is_url_line(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix("https://")
        .or_else(|| line.strip_prefix("http://"))
    else {
        return false;
    };
    !rest.is_empty() && rest.chars().all(|c| !js_whitespace(c))
}

/// Shift-Return inserts U+2028 instead of ending the paragraph.
pub(crate) const SOFT_RETURN: char = '\u{2028}';

/// The note's first text line: `\uFFFC` (attachment placeholders) removed,
/// line separators replaced with spaces, whitespace trimmed; empty lines
/// skipped.
pub(crate) fn first_line(note_text: &str) -> String {
    note_text
        .split('\n')
        .map(|line| {
            line.replace('\u{FFFC}', "")
                .replace(['\u{2028}', '\u{2029}'], " ")
                .trim()
                .to_string()
        })
        .find(|line| !line.is_empty())
        .unwrap_or_default()
}

/// Longest title taken from a note's first line, in characters.
const TITLE_LIMIT: usize = 200;

/// Apple truncates the stored title, so prefer the note's first text line.
/// List syntax stays in the body but not in the file name, and a URL-only
/// first line is kept in the body so the working URL is not lost from the
/// title decision (it is re-added in the body by the converter).
pub(crate) fn note_title(note_text: &str, stored: &str) -> String {
    let Some(title) = uncut_title(note_text) else {
        return stored.to_string();
    };
    if title.chars().count() > TITLE_LIMIT {
        let mut cut: String = title.chars().take(TITLE_LIMIT).collect();
        while cut.ends_with(char::is_whitespace) {
            cut.pop();
        }
        cut
    } else {
        title
    }
}

/// Whether [`note_title`] holds only the start of the note's first line.
pub(crate) fn title_is_cut(note_text: &str) -> bool {
    uncut_title(note_text).is_some_and(|title| title.chars().count() > TITLE_LIMIT)
}

/// The first line as a title, at its full length.
fn uncut_title(note_text: &str) -> Option<String> {
    let line = first_line(note_text);
    if line.is_empty() {
        return None;
    }
    let title = strip_leading_list_marker(&line).trim_start().to_string();
    Some(if title.is_empty() { line } else { title })
}

/// JS `/^(?:[-+*]|\d+[.)])\s+/`.
fn strip_leading_list_marker(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut idx = 0usize;
    if matches!(chars.first(), Some('-' | '+' | '*')) {
        idx = 1;
    } else {
        let mut digits = 0usize;
        while matches!(chars.get(idx), Some(c) if c.is_ascii_digit()) {
            digits += 1;
            idx += 1;
        }
        if digits == 0 || !matches!(chars.get(idx), Some('.' | ')')) {
            return line.to_string();
        }
        idx += 1;
    }
    if matches!(chars.get(idx), Some(c) if js_whitespace(*c)) {
        chars[idx + 1..].iter().collect()
    } else {
        line.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_fragments_like_the_reference() {
        // "Headings\n" -> ["Headings", "\n", ""]
        assert_eq!(split_fragments("Headings\n"), vec!["Headings", "\n", ""]);
        // Leading whitespace splits via ^\s+.
        assert_eq!(split_fragments("  a"), vec!["", "  ", "a"]);
        // Trailing whitespace via \s+$.
        assert_eq!(split_fragments("a  "), vec!["a", "  ", ""]);
        // A newline run swallows surrounding whitespace.
        assert_eq!(split_fragments("a \n b"), vec!["a", " \n ", "b"]);
        // Plain text stays whole.
        assert_eq!(split_fragments("a b"), vec!["a b"]);
        // Only whitespace: one separator, empty pieces.
        assert_eq!(split_fragments("   "), vec!["", "   ", ""]);
        // Mid-text blank line.
        assert_eq!(split_fragments("a\n\nb"), vec!["a", "\n\n", "b"]);
        // Interior space without newline is NOT a separator.
        assert_eq!(split_fragments("a b c"), vec!["a b c"]);
    }

    #[test]
    fn escapes_brackets_only() {
        assert_eq!(
            escape_brackets("a [link] to #nothing"),
            "a \\[link\\] to #nothing"
        );
        assert_eq!(escape_brackets("no brackets"), "no brackets");
    }

    #[test]
    fn escapes_tag_shapes_not_ordinary_hashes() {
        assert_eq!(
            escape_tag_hashes("Bugs go in Slack #web-issues, and #s means numbers."),
            "Bugs go in Slack \\#web-issues, and \\#s means numbers."
        );
        // C# / F# keep their hash (not preceded by whitespace).
        assert_eq!(
            escape_tag_hashes("Written in C# and F#."),
            "Written in C# and F#."
        );
        // Headings keep their hash (letters after, but # is at fragment start —
        // which WOULD escape; headings arrive as their own styleType, and the
        // reference behaves the same way, escaping only tag-shaped text that is
        // not a real heading run. A bare "## x" text fragment does get escaped
        // by the reference too.)
        assert_eq!(escape_tag_hashes("#2024"), "#2024");
        assert_eq!(
            escape_tag_hashes("start #gift ideas"),
            "start \\#gift ideas"
        );
    }

    #[test]
    fn url_lines_detected() {
        assert!(is_url_line("https://example.com"));
        assert!(is_url_line("http://x.co/a?b=1"));
        assert!(!is_url_line("see https://example.com"));
        assert!(!is_url_line("ftp://example.com"));
    }

    #[test]
    fn first_line_skips_placeholders_and_blanks() {
        let line = first_line("\u{FFFC}\u{FFFC}\n\nRome");
        assert_eq!(line, "Rome");
        assert_eq!(
            first_line("Photos\u{2028}from Rome\nMore"),
            "Photos from Rome"
        );
        assert_eq!(first_line(""), "");
    }

    #[test]
    fn titles_prefer_first_line() {
        assert_eq!(note_title("- why meetup\n- next", "stored"), "why meetup");
        assert_eq!(note_title("1. item\n", "stored"), "item");
        assert_eq!(note_title("2. no space", "stored"), "no space");
        // Attachment-only first line falls through to the next text line.
        assert_eq!(
            note_title("\u{FFFC}\nPhotos from Rome", "x"),
            "Photos from Rome"
        );
        // Soft return becomes a space in the title.
        assert_eq!(
            note_title("Sennheiser 416\u{2028}Deity - S-Mic 2S\nBody", "x"),
            "Sennheiser 416 Deity - S-Mic 2S"
        );
        // Nothing to go on: keep the stored title.
        assert_eq!(
            note_title("\u{FFFC}\n\u{FFFC}", "Photos from Rome"),
            "Photos from Rome"
        );
        // Long titles are cut at 200 chars.
        let long = "x".repeat(250);
        assert_eq!(note_title(&long, "s"), long[..200]);
    }
}
