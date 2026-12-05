use crate::security::{sanitize_identifier_text, sanitize_prose_text, LinkPolicy};

use super::InlineSpan;

#[derive(Default)]
struct DeadDelimiters {
    backtick: bool,
    wikilink: bool,
    md_link: bool,
    strong: bool,
    emphasis: bool,
    strike: bool,
    highlight: bool,
}

/// Tokenizes inline spans in strict O(N) time without recursive backtracking.
pub fn parse_inlines(input: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut text_buf = String::new();
    let mut pos = 0;
    let mut dead = DeadDelimiters::default();

    while pos < input.len() {
        let rem = &input[pos..];

        // Backslash escape for punctuation/markdown delimiters.
        if let Some(after_slash) = rem.strip_prefix('\\') {
            if let Some(next_ch) = after_slash.chars().next() {
                if is_escapable(next_ch) {
                    text_buf.push(next_ch);
                    pos += 1 + next_ch.len_utf8();
                    continue;
                }
            }
        }

        if !dead.backtick {
            if let Some(rest) = rem.strip_prefix('`') {
                if let Some(end) = rest.find('`') {
                    flush_text(&mut text_buf, &mut spans);
                    spans.push(InlineSpan::Code(sanitize_prose_text(&rest[..end])));
                    pos += 1 + end + 1;
                    continue;
                }
                dead.backtick = true;
            }
        }

        if !dead.wikilink {
            if let Some(rest) = rem.strip_prefix("![[") {
                if let Some(end) = rest.find("]]") {
                    flush_text(&mut text_buf, &mut spans);
                    let (target, alias) = split_wikilink_inner(&rest[..end]);
                    spans.push(InlineSpan::Embed { target, alias });
                    pos += 3 + end + 2;
                    continue;
                }
                dead.wikilink = true;
            }
        }

        if !dead.md_link && rem.starts_with("![") {
            let (parsed, eof) = try_parse_md_link(&rem[1..]);
            if let Some((alt, url, consumed)) = parsed {
                flush_text(&mut text_buf, &mut spans);
                let trimmed_url = url.trim();
                let disposition = LinkPolicy::classify(trimmed_url);
                spans.push(InlineSpan::Image {
                    alt: sanitize_prose_text(alt),
                    url: sanitize_identifier_text(trimmed_url),
                    disposition,
                });
                pos += 1 + consumed;
                continue;
            }
            if eof {
                dead.md_link = true;
            }
        }

        if !dead.wikilink {
            if let Some(rest) = rem.strip_prefix("[[") {
                if let Some(end) = rest.find("]]") {
                    flush_text(&mut text_buf, &mut spans);
                    let (target, alias) = split_wikilink_inner(&rest[..end]);
                    spans.push(InlineSpan::Wikilink { target, alias });
                    pos += 2 + end + 2;
                    continue;
                }
                dead.wikilink = true;
            }
        }

        if !dead.md_link && rem.starts_with('[') {
            let (parsed, eof) = try_parse_md_link(rem);
            if let Some((label, url, consumed)) = parsed {
                flush_text(&mut text_buf, &mut spans);
                let trimmed_url = url.trim();
                let disposition = LinkPolicy::classify(trimmed_url);
                spans.push(InlineSpan::Link {
                    label: sanitize_prose_text(label),
                    url: sanitize_identifier_text(trimmed_url),
                    disposition,
                });
                pos += consumed;
                continue;
            }
            if eof {
                dead.md_link = true;
            }
        }

        if !dead.strong {
            if let Some(rest) = rem.strip_prefix("**") {
                if let Some(end) = rest.find("**") {
                    flush_text(&mut text_buf, &mut spans);
                    spans.push(InlineSpan::Strong(sanitize_prose_text(&rest[..end])));
                    pos += 2 + end + 2;
                    continue;
                }
                dead.strong = true;
            }
        }

        if !dead.emphasis {
            if let Some(rest) = rem.strip_prefix('*') {
                if !rest.starts_with('*') {
                    if let Some(end) = rest.find('*') {
                        flush_text(&mut text_buf, &mut spans);
                        spans.push(InlineSpan::Emphasis(sanitize_prose_text(&rest[..end])));
                        pos += 1 + end + 1;
                        continue;
                    }
                    dead.emphasis = true;
                }
            }
        }

        if !dead.strike {
            if let Some(rest) = rem.strip_prefix("~~") {
                if let Some(end) = rest.find("~~") {
                    flush_text(&mut text_buf, &mut spans);
                    spans.push(InlineSpan::Strikethrough(sanitize_prose_text(&rest[..end])));
                    pos += 2 + end + 2;
                    continue;
                }
                dead.strike = true;
            }
        }

        if !dead.highlight {
            if let Some(rest) = rem.strip_prefix("==") {
                if let Some(end) = rest.find("==") {
                    flush_text(&mut text_buf, &mut spans);
                    let (color, text) = parse_highlight_inner(&rest[..end]);
                    spans.push(InlineSpan::Highlight {
                        color,
                        text: sanitize_prose_text(text),
                    });
                    pos += 2 + end + 2;
                    continue;
                }
                dead.highlight = true;
            }
        }

        if rem.starts_with('#') && is_tag_boundary(input, pos) {
            if let Some(tag_len) = scan_tag_len(&rem[1..]) {
                flush_text(&mut text_buf, &mut spans);
                spans.push(InlineSpan::Tag(sanitize_identifier_text(
                    &rem[..1 + tag_len],
                )));
                pos += 1 + tag_len;
                continue;
            }
        }

        let ch = rem.chars().next().unwrap();
        text_buf.push(ch);
        pos += ch.len_utf8();
    }

    flush_text(&mut text_buf, &mut spans);
    spans
}

fn is_escapable(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '*' | '[' | ']' | '`' | '~' | '=' | '#' | '!' | '(' | ')'
    )
}

fn split_wikilink_inner(inner: &str) -> (String, Option<String>) {
    match inner.split_once('|') {
        Some((t, a)) => (
            sanitize_identifier_text(t.trim()),
            Some(sanitize_prose_text(a.trim())),
        ),
        None => (sanitize_identifier_text(inner.trim()), None),
    }
}

fn parse_highlight_inner(inner: &str) -> (Option<String>, &str) {
    let prefixes: &[(&str, &str)] = &[
        ("🔴", "red"),
        ("🟠", "orange"),
        ("🟡", "yellow"),
        ("🟢", "green"),
        ("🔵", "blue"),
        ("🟣", "purple"),
    ];
    for (emoji, name) in prefixes {
        if let Some(rest) = inner.strip_prefix(emoji) {
            return (
                Some((*name).to_string()),
                rest.strip_prefix(' ').unwrap_or(rest),
            );
        }
    }
    (None, inner)
}

fn flush_text(buf: &mut String, spans: &mut Vec<InlineSpan>) {
    if !buf.is_empty() {
        let clean = sanitize_prose_text(buf);
        if let Some(InlineSpan::Text(prev)) = spans.last_mut() {
            prev.push_str(&clean);
        } else {
            spans.push(InlineSpan::Text(clean));
        }
        buf.clear();
    }
}

/// Parses `[label](url)` starting at `[`, rejecting nested `[` or unlinked `]`
/// inside `label` and supporting balanced `(`...`)` inside `url`.
/// Returns `(Option<(label, url, consumed_bytes)>, scanned_to_eof_without_match)`.
fn try_parse_md_link(rem: &str) -> (Option<(&str, &str, usize)>, bool) {
    let bytes = rem.as_bytes();
    if bytes.first() != Some(&b'[') {
        return (None, false);
    }

    let mut i = 1usize;
    let label_end = loop {
        if i >= bytes.len() {
            return (None, true);
        }
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b'[' | b'\n' => return (None, false),
            b']' => {
                if bytes.get(i + 1) == Some(&b'(') {
                    break i;
                }
                return (None, false);
            }
            _ => i += 1,
        }
    };

    let url_start = label_end + 2;
    let mut j = url_start;
    let mut paren_depth = 0usize;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => j = (j + 2).min(bytes.len()),
            b'\n' => return (None, false),
            b'(' => {
                paren_depth += 1;
                j += 1;
            }
            b')' => {
                if paren_depth == 0 {
                    let label = &rem[1..label_end];
                    let url = &rem[url_start..j];
                    return (Some((label, url, j + 1)), false);
                }
                paren_depth -= 1;
                j += 1;
            }
            _ => j += 1,
        }
    }
    (None, true)
}

fn is_tag_boundary(input: &str, pos: usize) -> bool {
    pos == 0
        || input[..pos]
            .chars()
            .next_back()
            .is_some_and(|ch| !(ch.is_alphanumeric() || ch == ':'))
}

fn scan_tag_len(after_hash: &str) -> Option<usize> {
    let mut len = 0usize;
    let mut has_non_digit = false;
    for ch in after_hash.chars() {
        if ch.is_alphanumeric() || matches!(ch, '_' | '-' | '/') {
            if ch.is_alphabetic() || ch == '-' || ch == '_' {
                has_non_digit = true;
            }
            len += ch.len_utf8();
        } else {
            break;
        }
    }
    (len > 0 && has_non_digit).then_some(len)
}
