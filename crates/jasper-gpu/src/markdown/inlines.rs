use jasper_core::scanner::{can_open_tag, split_alias, tag_name_len};

use crate::security::{sanitize_identifier_text, sanitize_prose_text, LinkDisposition, LinkPolicy};

use super::InlineSpan;
use std::collections::HashMap;

/// The URL to store on a span and its disposition. Sanitizing can turn an
/// unrecognized raw URL into a real scheme (`java\u{85}script:` becomes
/// `javascript:`), so the stored form is what gets classified; a raw form
/// that is blocked (control or BiDi characters) stays blocked.
fn classify_stored_url(raw: &str) -> (String, LinkDisposition) {
    let trimmed = raw.trim();
    let stored = sanitize_identifier_text(trimmed);
    let disposition = match LinkPolicy::classify(trimmed) {
        blocked @ LinkDisposition::Blocked { .. } => blocked,
        _ => LinkPolicy::classify(&stored),
    };
    (stored, disposition)
}

/// Which delimiters have no closer left. Whether a delimiter can close
/// depends only on the characters around it, so once a search has found none,
/// no later opener will find one either.
#[derive(Default)]
struct DeadDelimiters {
    wikilink: bool,
    md_link: bool,
    strong: bool,
    emphasis: bool,
    strike: bool,
    highlight: bool,
}

/// Every backtick run by length, so finding the closer of a code span never
/// rescans the line (one failed search per run length would).
struct BacktickRuns {
    /// Start offsets per run length, last one first.
    starts: HashMap<usize, Vec<usize>>,
}

impl BacktickRuns {
    fn index(input: &str) -> Self {
        let mut starts: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut pos = 0;
        while let Some(at) = input[pos..].find('`') {
            let start = pos + at;
            let len = run_len(&input[start..], b'`');
            starts.entry(len).or_default().push(start);
            pos = start + len;
        }
        starts.values_mut().for_each(|list| list.reverse());
        Self { starts }
    }

    /// Start of the first run of exactly `len` backticks at or after `from`.
    /// `from` must not go backwards between calls.
    fn next(&mut self, len: usize, from: usize) -> Option<usize> {
        let list = self.starts.get_mut(&len)?;
        while *list.last()? < from {
            list.pop();
        }
        list.last().copied()
    }
}

fn run_len(text: &str, delimiter: u8) -> usize {
    text.bytes().take_while(|&b| b == delimiter).count()
}

/// Whether the text after a delimiter lets it open a span: `a == b` and
/// `2 * 3` are plain text.
fn can_open(rest: &str) -> bool {
    rest.chars().next().is_some_and(|ch| !ch.is_whitespace())
}

/// Offset of the first `delimiter` in `rest` that can close a span: not the
/// first thing in it, and not after a space.
fn find_closer(rest: &str, delimiter: &str) -> Option<usize> {
    rest.match_indices(delimiter)
        .map(|(at, _)| at)
        .find(|&at| can_close(&rest[..at]))
}

/// [`find_closer`] for a single `*`, which a `**` inside the span is not.
fn find_emphasis_closer(rest: &str) -> Option<usize> {
    let mut pos = 0;
    while let Some(at) = rest[pos..].find('*') {
        let start = pos + at;
        let len = run_len(&rest[start..], b'*');
        if len != 2 && can_close(&rest[..start]) {
            return Some(start + len - 1);
        }
        pos = start + len;
    }
    None
}

fn can_close(before: &str) -> bool {
    before
        .chars()
        .next_back()
        .is_some_and(|ch| !ch.is_whitespace())
}

/// Tokenizes inline spans in strict O(N) time without recursive backtracking.
pub fn parse_inlines(input: &str) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let mut text_buf = String::new();
    let mut pos = 0;
    let mut dead = DeadDelimiters::default();
    let mut backticks = BacktickRuns::index(input);

    while pos < input.len() {
        let rem = &input[pos..];

        // Backslash escape for punctuation/markdown delimiters.
        if let Some(after_slash) = rem.strip_prefix('\\') {
            if let Some(next_ch) = after_slash.chars().next() {
                if next_ch.is_ascii_punctuation() {
                    text_buf.push(next_ch);
                    pos += 1 + next_ch.len_utf8();
                    continue;
                }
            }
        }

        if rem.starts_with('`') {
            let len = run_len(rem, b'`');
            let body = pos + len;
            if let Some(end) = backticks.next(len, body) {
                flush_text(&mut text_buf, &mut spans);
                spans.push(InlineSpan::Code(sanitize_prose_text(&input[body..end])));
                pos = end + len;
            } else {
                text_buf.push_str(&rem[..len]);
                pos = body;
            }
            continue;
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
                let (url, disposition) = classify_stored_url(url);
                spans.push(InlineSpan::Image {
                    alt: sanitize_prose_text(alt),
                    url,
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
                let (url, disposition) = classify_stored_url(url);
                spans.push(InlineSpan::Link {
                    label: sanitize_prose_text(label),
                    url,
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
            if let Some(rest) = rem.strip_prefix("**").filter(|rest| can_open(rest)) {
                if let Some(end) = find_closer(rest, "**") {
                    flush_text(&mut text_buf, &mut spans);
                    spans.push(InlineSpan::Strong(sanitize_prose_text(&rest[..end])));
                    pos += 2 + end + 2;
                    continue;
                }
                dead.strong = true;
            }
        }

        if !dead.emphasis {
            if let Some(rest) = rem.strip_prefix('*').filter(|rest| can_open(rest)) {
                if !rest.starts_with('*') {
                    if let Some(end) = find_emphasis_closer(rest) {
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
            if let Some(rest) = rem.strip_prefix("~~").filter(|rest| can_open(rest)) {
                if let Some(end) = find_closer(rest, "~~") {
                    flush_text(&mut text_buf, &mut spans);
                    spans.push(InlineSpan::Strikethrough(sanitize_prose_text(&rest[..end])));
                    pos += 2 + end + 2;
                    continue;
                }
                dead.strike = true;
            }
        }

        if !dead.highlight {
            if let Some(rest) = rem.strip_prefix("==").filter(|rest| can_open(rest)) {
                if let Some(end) = find_closer(rest, "==") {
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

        if rem.starts_with('#') && can_open_tag(input, pos) {
            if let Some(tag_len) = tag_name_len(&rem[1..]) {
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

fn split_wikilink_inner(inner: &str) -> (String, Option<String>) {
    let (target, alias) = split_alias(inner);
    (
        sanitize_identifier_text(target.trim()),
        alias.map(|a| sanitize_prose_text(a.trim())),
    )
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
