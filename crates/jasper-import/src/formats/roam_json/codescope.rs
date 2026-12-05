//! Code-scoped rewriting: the ports of the reference `markdown.ts` helpers
//! that split prose from inline and fenced code, so Roam markup inside
//! code samples survives the conversion untouched.

/// One slice of a block string: either code (inline span or fence) or
/// prose a rewrite may touch.
pub(crate) struct CodeSegment {
    pub code: bool,
    pub text: String,
}

fn strip_list_marker(s: &str) -> &str {
    let bytes = s.as_bytes();
    if matches!(bytes.first(), Some(b'-') | Some(b'*') | Some(b'+'))
        && bytes.get(1).is_some_and(|b| *b == b' ' || *b == b'\t')
    {
        let after = &s[1..];
        let ws = after.len() - after.trim_start_matches([' ', '\t']).len();
        return &s[1 + ws..];
    }
    s
}

/// `(delimiter char, run length, rest of line)` of a fence delimiter at
/// the start of a line, behind indentation and an optional list marker:
/// `^[ \t]*(?:[-*+]\s+)?([`~]{3,})`.
fn fence_run_at(line: &str) -> Option<(char, usize, &str)> {
    let indented = line.trim_start_matches([' ', '\t']);
    let after_list = strip_list_marker(indented);
    let run_char = after_list.chars().next()?;
    if run_char != '`' && run_char != '~' {
        return None;
    }
    let run_len = after_list.chars().take_while(|c| *c == run_char).count();
    if run_len < 3 {
        return None;
    }
    Some((run_char, run_len, &after_list[run_len..]))
}

/// Whether the line closes the fence it sits in (`FENCE_CLOSE_LINE`):
/// the delimiter run, an optional ` ^anchor`, then the end of the line.
fn fence_close_at(line: &str) -> Option<(char, usize)> {
    let (run_char, run_len, mut rest) = fence_run_at(line)?;
    // Optional `[ \t]+\^[A-Za-z0-9_-]+`.
    let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if spaces > 0 {
        let body = &rest[spaces..];
        if let Some(after_anchor) = body.strip_prefix('^') {
            let anchor_len = after_anchor
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .count();
            if anchor_len > 0 {
                rest = &after_anchor[anchor_len..];
            }
        }
    }
    let rest = rest.trim_end_matches([' ', '\t', '\r']);
    if rest.is_empty() {
        Some((run_char, run_len))
    } else {
        None
    }
}

/// Whether the line opens a fence whose info string does not repeat the
/// delimiter (which would make it inline code, not a fence).
fn fence_opens(line: &str) -> Option<(char, usize)> {
    let (run_char, run_len, after) = fence_run_at(line)?;
    let run: String = std::iter::repeat_n(run_char, run_len).collect();
    if after.contains(&run) {
        None
    } else {
        Some((run_char, run_len))
    }
}

/// Split text into code and prose segments (`codeSegments`). Fenced code
/// (backtick or tilde, three or more, behind an optional list marker)
/// claims whole lines; inline backtick spans split the rest. Text with
/// neither backtick nor tilde is one prose segment.
pub(crate) fn code_segments(text: &str) -> Vec<CodeSegment> {
    if !text.contains('`') && !text.contains('~') {
        return vec![CodeSegment {
            code: false,
            text: text.to_string(),
        }];
    }

    // Fenced pass: whole lines, each keeping its newline, merged into
    // consecutive runs of the same kind.
    let mut fenced: Vec<(bool, String)> = Vec::new();
    fn push(code: bool, value: &str, runs: &mut Vec<(bool, String)>) {
        if value.is_empty() {
            return;
        }
        match runs.last_mut() {
            Some((last_code, last_text)) if *last_code == code => last_text.push_str(value),
            _ => runs.push((code, value.to_string())),
        }
    }

    let mut fence: Option<(char, usize)> = None;
    let mut lines = text.split('\n').peekable();
    while let Some(line) = lines.next() {
        // The source scan `[^\n]*(?:\n|$)` keeps each line's newline; the
        // empty final segment after a trailing newline contributes nothing.
        let with_newline = if lines.peek().is_some() {
            format!("{line}\n")
        } else {
            line.to_string()
        };
        if with_newline.is_empty() {
            continue;
        }
        if let Some((marker, len)) = fence {
            push(true, &with_newline, &mut fenced);
            if let Some((close_char, close_len)) = fence_close_at(line) {
                if close_char == marker && close_len >= len {
                    fence = None;
                }
            }
            continue;
        }
        match fence_opens(line) {
            None => push(false, &with_newline, &mut fenced),
            Some(open) => {
                push(true, &with_newline, &mut fenced);
                fence = Some(open);
            }
        }
    }

    // Inline pass: each prose run splits on `(`+[^`]*`+)` spans.
    let mut segments = Vec::new();
    for (code, chunk) in fenced {
        if code {
            segments.push(CodeSegment { code, text: chunk });
            continue;
        }
        for (index, piece) in split_inline_code(&chunk) {
            if piece.is_empty() {
                continue;
            }
            segments.push(CodeSegment {
                code: index % 2 == 1,
                text: piece.to_string(),
            });
        }
    }
    segments
}

/// Split on `(`+[^`]*`+)`: odd indexes are inline code spans.
fn split_inline_code(text: &str) -> Vec<(usize, &str)> {
    let mut pieces = Vec::new();
    let bytes = text.as_bytes();
    let mut at = 0usize;
    let mut start = 0usize;
    while at < bytes.len() {
        if bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let open_len = text[at..].chars().take_while(|c| *c == '`').count();
        // `[^`]*` — any characters but a backtick, then a backtick run.
        let mut probe = at + open_len;
        let mut close = None;
        while probe < bytes.len() {
            if bytes[probe] == b'`' {
                close = Some(probe);
                break;
            }
            probe += 1;
        }
        match close {
            Some(close) => {
                let close_len = text[close..].chars().take_while(|c| *c == '`').count();
                pieces.push((0, &text[start..at]));
                pieces.push((1, &text[at..close + close_len]));
                at = close + close_len;
                start = at;
            }
            None => break,
        }
    }
    pieces.push((0, &text[start..]));
    pieces
}

/// Rewrite prose through `rewrite`, leaving inline and fenced code
/// untouched (`outsideMarkdownCode`).
pub(crate) fn outside_markdown_code(text: &str, rewrite: &mut dyn FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    for segment in code_segments(text) {
        if segment.code {
            out.push_str(&segment.text);
        } else {
            out.push_str(&rewrite(&segment.text));
        }
    }
    out
}

/// Rewrite through `rewrite`, leaving only inline backtick spans alone
/// (`outsideCodeSpans`). No fence awareness, matching the source helper.
pub(crate) fn outside_code_spans(text: &str, rewrite: impl Fn(&str) -> String) -> String {
    split_inline_code(text)
        .into_iter()
        .map(|(index, piece)| {
            if index % 2 == 1 {
                piece.to_string()
            } else {
                rewrite(piece)
            }
        })
        .collect()
}

/// `^\s*```.*\S```\s*$` — one line that both opens and closes a fence
/// with content between the delimiters. Such a line never opens.
fn fence_line_self_closing(line: &str) -> bool {
    let trimmed = line.trim();
    if !trimmed.starts_with("```") {
        return false;
    }
    let rest = &trimmed[3..];
    // Find a closing ``` whose preceding content has a non-space and whose
    // tail is blank.
    let mut from = 0usize;
    while let Some(rel) = rest[from..].find("```") {
        let at = from + rel;
        if rest[..at].chars().any(|c| !c.is_whitespace())
            && rest[at + 3..].chars().all(|c| c.is_whitespace())
        {
            return true;
        }
        from = at + 1;
    }
    false
}

/// Normalize fences so both delimiters stand on their own lines
/// (`withFencesOnTheirOwnLines`). A closing fence glued to the last line
/// of code is split off; a fence that already closes alone is untouched.
pub(crate) fn with_fences_on_their_own_lines(text: &str) -> String {
    if !text.contains("```") {
        return text.to_string();
    }
    let mut written: Vec<String> = Vec::new();
    let mut open = false;

    for line in text.split('\n') {
        if !open {
            written.push(line.to_string());
            if line.trim_start().starts_with("```") && !fence_line_self_closing(line) {
                open = true;
            }
            continue;
        }

        // `^(.*\S)\s*```$` — a glued closing fence.
        let trimmed_end = line.trim_end();
        if trimmed_end.len() > 3 && trimmed_end.ends_with("```") {
            let content = trimmed_end[..trimmed_end.len() - 3].trim_end();
            if content.chars().any(|c| !c.is_whitespace()) {
                written.push(content.to_string());
                written.push("```".to_string());
                open = false;
                continue;
            }
        }

        written.push(line.to_string());
        if line.trim() == "```" {
            open = false;
        }
    }

    written.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_is_rewritten_and_code_is_not() {
        let out = outside_markdown_code("a `{{[[TODO]]}}` b", &mut |s| s.to_uppercase());
        assert_eq!(out, "A `{{[[TODO]]}}` B");
        let out = outside_markdown_code("no code here", &mut |s| s.to_uppercase());
        assert_eq!(out, "NO CODE HERE");
        let out = outside_markdown_code("```js\nkeep {{x}}\n```\nafter {{y}}", &mut |s| {
            s.replace("{{x}}", "REPLACED").replace("{{y}}", "REPLACED")
        });
        assert_eq!(out, "```js\nkeep {{x}}\n```\nafter REPLACED");
        // An unclosed inline span does not swallow the rest.
        let out = outside_markdown_code("a `open b", &mut |s| s.to_uppercase());
        assert_eq!(out, "A `OPEN B");
    }

    #[test]
    fn outside_code_spans_protects_only_inline_spans() {
        let out = outside_code_spans("x `{{query}}` y", |s| s.to_uppercase());
        assert_eq!(out, "X `{{query}}` Y");
        // A fenced block reads as one backtick span (the source character
        // class has no newline exclusion), so it is protected too.
        let out = outside_code_spans("```\n{{query}}\n```", |s| s.to_uppercase());
        assert_eq!(out, "```\n{{query}}\n```");
    }

    #[test]
    fn glued_fences_get_their_own_line() {
        assert_eq!(
            with_fences_on_their_own_lines("```js\none();\ntwo();```"),
            "```js\none();\ntwo();\n```"
        );
        assert_eq!(
            with_fences_on_their_own_lines("```js\none();\n```"),
            "```js\none();\n```"
        );
        assert_eq!(with_fences_on_their_own_lines("plain text"), "plain text");
        // A fence open and closed on one line does not open.
        assert_eq!(
            with_fences_on_their_own_lines("```code``` after"),
            "```code``` after"
        );
    }

    #[test]
    fn segments_split_code_and_prose() {
        let segments: Vec<(bool, String)> = code_segments("a `b` c\n```js\nx\n```\ntail")
            .into_iter()
            .map(|s| (s.code, s.text))
            .collect();
        assert_eq!(
            segments,
            vec![
                (false, "a ".to_string()),
                (true, "`b`".to_string()),
                (false, " c\n".to_string()),
                (true, "```js\nx\n```\n".to_string()),
                (false, "tail".to_string()),
            ]
        );
    }

    #[test]
    fn fence_opening_rules() {
        assert_eq!(fence_opens("```js"), Some(('`', 3)));
        assert_eq!(fence_opens("  ```"), Some(('`', 3)));
        assert_eq!(fence_opens("- ```js"), Some(('`', 3)));
        // An info string repeating the delimiter run is not a fence.
        assert_eq!(fence_opens("~~~ ~~~"), None);
        assert_eq!(fence_opens("```js ```"), None);
        // A short run inside the info string does not repeat it.
        assert_eq!(fence_opens("``` ` ``"), Some(('`', 3)));
        assert_eq!(fence_opens("code"), None);
        assert_eq!(fence_opens("`` two"), None);
    }
}
