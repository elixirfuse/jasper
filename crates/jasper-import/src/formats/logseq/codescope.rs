//! Code-scoped rewriting: the shared helpers that split prose from inline
//! and fenced code, so markup inside code samples survives conversion
//! untouched. Ported alongside the other fence helpers for this module's
//! use (link, tag, asset, and query rewrites all need them).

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

/// Whether the line closes the fence it sits in: the delimiter run, an
/// optional ` ^anchor`, then the end of the line.
fn fence_close_at(line: &str) -> Option<(char, usize)> {
    let (run_char, run_len, mut rest) = fence_run_at(line)?;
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

/// Split text into code and prose segments. Fenced code (backtick or
/// tilde, three or more, behind an optional list marker) claims whole
/// lines; inline backtick spans split the rest. Text with neither
/// backtick nor tilde is one prose segment.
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
            Some((marker, len)) => {
                push(true, &with_newline, &mut fenced);
                fence = Some((marker, len));
            }
            None => push(false, &with_newline, &mut fenced),
        }
    }

    // Inline pass: backtick spans split the prose runs.
    let mut segments: Vec<CodeSegment> = Vec::new();
    for (code, text) in fenced {
        if code {
            segments.push(CodeSegment { code, text });
            continue;
        }
        let pieces = split_inline_spans(&text);
        for (index, value) in pieces.into_iter().enumerate() {
            if value.is_empty() {
                continue;
            }
            segments.push(CodeSegment {
                code: index % 2 == 1,
                text: value,
            });
        }
    }
    segments
}

/// Split on `` `+[^`]*`+ `` runs, keeping the runs at odd indexes.
fn split_inline_spans(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut pieces: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run_start = i;
            let run_char = bytes[i];
            let mut j = i;
            while j < bytes.len() && bytes[j] == run_char {
                j += 1;
            }
            // A closing run of the same delimiter: scan for the next run.
            let mut k = j;
            let mut found = None;
            while k < bytes.len() {
                if bytes[k] == run_char {
                    let mut m = k;
                    while m < bytes.len() && bytes[m] == run_char {
                        m += 1;
                    }
                    found = Some(m);
                    break;
                }
                k += 1;
            }
            if let Some(end) = found {
                // The prose before the span is one piece (even index);
                // the whole span `` `..` `` is the next (odd, code).
                pieces.push(std::mem::take(&mut current));
                pieces.push(text[run_start..end].to_string());
                i = end;
                continue;
            }
            // An unterminated run stays prose.
            current.push_str(&text[run_start..j]);
            i = j;
            continue;
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        current.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    pieces.push(current);
    pieces
}

/// Rewrites Markdown prose without changing inline or fenced code.
pub(crate) fn outside_markdown_code(text: &str, rewrite: &mut dyn FnMut(&str) -> String) -> String {
    let mut written = String::with_capacity(text.len());
    for segment in code_segments(text) {
        if segment.code {
            written.push_str(&segment.text);
        } else {
            written.push_str(&rewrite(&segment.text));
        }
    }
    written
}

/// Rewrites only the text outside inline backtick spans (fenced blocks
/// pass through unchanged here because callers hand them line-scoped).
pub(crate) fn outside_code_spans(text: &str, mut rewrite: impl FnMut(&str) -> String) -> String {
    let pieces = split_inline_spans(text);
    let mut written = String::with_capacity(text.len());
    for (index, piece) in pieces.into_iter().enumerate() {
        if index % 2 == 1 {
            written.push_str(&piece);
        } else {
            written.push_str(&rewrite(&piece));
        }
    }
    written
}

/// Marks each byte that belongs to inline or fenced code, for rewrites
/// whose matches may span a code span.
pub(crate) fn code_mask(text: &str) -> Vec<bool> {
    let mut mask = Vec::with_capacity(text.len());
    for segment in code_segments(text) {
        mask.extend(std::iter::repeat_n(segment.code, segment.text.len()));
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_code_rewrites_prose_only() {
        let out = outside_markdown_code("a `{{x}}` b", &mut |s| s.to_uppercase());
        assert_eq!(out, "A `{{x}}` B");
        let out = outside_markdown_code("no code here", &mut |s| s.to_uppercase());
        assert_eq!(out, "NO CODE HERE");
        let out = outside_markdown_code("```js\nkeep {{x}}\n```\nafter {{y}}", &mut |s| {
            s.to_uppercase()
        });
        assert_eq!(out, "```js\nkeep {{x}}\n```\nAFTER {{Y}}");
    }

    #[test]
    fn outside_code_spans_protects_only_inline_spans() {
        assert_eq!(
            outside_code_spans("x `{{q}}` y", |s| s.to_uppercase()),
            "X `{{q}}` Y"
        );
        assert_eq!(
            outside_code_spans("```\n{{q}}\n```", |s| s.to_uppercase()),
            "```\n{{q}}\n```"
        );
    }

    #[test]
    fn mask_marks_code_bytes() {
        let text = "a `b` c";
        let mask = code_mask(text);
        assert_eq!(mask.len(), text.len());
        assert!(!mask[0]);
        assert!(mask[3]);
        assert!(!mask[6]);
    }

    #[test]
    fn segments_round_trip() {
        let text = "a `b` c\n```js\nx\n```\ntail";
        let joined: String = code_segments(text).into_iter().map(|s| s.text).collect();
        assert_eq!(joined, text);
    }
}
