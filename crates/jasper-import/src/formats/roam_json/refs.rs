//! Hand-rolled matchers for the Roam markup a block string can contain:
//! block references, component names, embeds, tags, style references,
//! media players, and emphasis the destination vault spells differently.
//!
//! The reference implementation drives these with regular expressions;
//! this crate carries no regex engine (matching the repo's precedent for
//! bounded hand-written parsers over untrusted vault input), so each
//! pattern is scanned directly with the same left-to-right, non-overlapping,
//! shortest-match semantics as the source expressions.

use crate::scan::{ForwardFind, SearchMemo};
use std::collections::HashMap;

/// A word character, as `\w` spells it (ASCII letters, digits, underscore).
fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether `text` is shaped like a Roam block id: exactly nine characters
/// of letters, digits, underscore, or hyphen (`looksLikeBlockId`).
pub(crate) fn looks_like_block_id(text: &str) -> bool {
    text.len() == 9
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// End of the `[A-Za-z0-9_-]+` run at `start` when `))` closes it: a Roam
/// id, whatever its length (a daily page's is ten characters).
fn block_id_end(input: &str, start: usize) -> Option<usize> {
    let run = input.as_bytes()[start..]
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        .count();
    (run > 0 && input[start + run..].starts_with("))")).then_some(start + run)
}

/// Every balanced `open`..`close` pair that stands on one line, as opener
/// position to closer position. One pass, so nesting stays linear.
fn matching_pairs(input: &str, open: &str, close: &str) -> HashMap<usize, usize> {
    let mut pairs = HashMap::new();
    let mut openers: Vec<usize> = Vec::new();
    let bytes = input.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at..].starts_with(open.as_bytes()) {
            openers.push(at);
            at += open.len();
        } else if bytes[at..].starts_with(close.as_bytes()) {
            if let Some(opener) = openers.pop() {
                pairs.insert(opener, at);
            }
            at += close.len();
        } else {
            if bytes[at] == b'\n' {
                openers.clear();
            }
            at += 1;
        }
    }
    pairs
}

/// The ids of every `((uid))` shape in `input`, in order
/// (`extractBlockReferenceUIDs`). The reference expression is
/// `\(\(\b(.*?)\b\)\)`: the content must begin and end on a word
/// character, and the match is the shortest one that does. Content made
/// only of id characters also matches with a hyphen at its edges.
pub(crate) fn extract_block_reference_uids(input: &str) -> Vec<String> {
    let mut uids = Vec::new();
    scan_block_refs(input, |_, uid| {
        uids.push(uid.to_string());
        None
    });
    uids
}

/// Walk every `\(\(\b(.*?)\b\)\)` match, left to right. `visit` receives
/// the whole match and the inner id; returning `Some(text)` replaces the
/// match, `None` keeps it.
pub(crate) fn scan_block_refs(
    input: &str,
    mut visit: impl FnMut(&str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    // "First `))` at or after a position with a word char before it" does
    // not depend on where the `((` was, so answers carry over: walking to
    // the end per unclosed `((` was quadratic.
    let mut closer = SearchMemo::new();
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("((") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let start = at + 2;
        // `\b` on the inside edge: the first content character is a word
        // character (the `(` before it never is).
        let wordy_start = start < bytes.len() && input[start..].chars().next().is_some_and(is_word);
        // Shortest content ending on a word character and followed by `))`.
        let mut matched = block_id_end(input, start);
        if matched.is_none() && wordy_start {
            matched = closer.find(start + 1, bytes.len(), |from| {
                let mut probe = from;
                while probe < bytes.len() {
                    if input[probe..].starts_with("))")
                        && input[..probe].chars().next_back().is_some_and(is_word)
                    {
                        return Some(probe);
                    }
                    probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
                }
                None
            });
        }
        match matched {
            Some(end) => {
                let whole = &input[at..end + 2];
                let uid = &input[start..end];
                match visit(whole, uid) {
                    Some(text) => out.push_str(&text),
                    None => out.push_str(whole),
                }
                at = end + 2;
            }
            None => {
                // The source expression retries one character forward, so
                // `(((uid)))` matches starting at the second paren.
                out.push('(');
                at += 1;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Replace `[alias](((uid)))` references (an aliased block reference).
/// `visit` receives the alias and the id; returning `None` keeps the
/// match. The reference expression is `\[([^[\]]+?)\]\(\(\((.+?)\)\)\)`.
pub(crate) fn scan_aliased_refs(
    input: &str,
    mut visit: impl FnMut(&str, &str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    // Shared searches, as in `scan_aliased_wikilinks`.
    let mut bracket = ForwardFind::any_byte(b"[]");
    let mut uid_close = ForwardFind::new(")))");
    let mut newline = ForwardFind::new("\n");
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] != b'[' {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        // Alias characters: anything but `[` and `]` (newlines included,
        // as the source character class does).
        let close = bracket.find(input, at + 1).filter(|p| bytes[*p] == b']');
        let Some(close) = close else {
            out.push('[');
            at += 1;
            continue;
        };
        // `](((` must follow the alias.
        if !input[close..].starts_with("](((") {
            out.push('[');
            at += 1;
            continue;
        }
        let uid_start = close + 4;
        // Shortest id ending right before `)))`, on one line.
        let uid_end = uid_close
            .find(input, uid_start)
            .filter(|end| newline.find(input, uid_start).is_none_or(|nl| nl > *end));
        let Some(uid_end) = uid_end else {
            out.push('[');
            at += 1;
            continue;
        };
        let alias = &input[at + 1..close];
        let uid = &input[uid_start..uid_end];
        match visit(&input[at..uid_end + 3], alias, uid) {
            Some(text) => out.push_str(&text),
            None => out.push_str(&input[at..uid_end + 3]),
        }
        at = uid_end + 3;
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Rewrite `{{[[name]]` component heads to `{{name` (`namedComponentRe`).
/// A component names itself in brackets, which is not a page reference.
/// The recognized names, case-insensitively: TODO, DONE, table, query,
/// embed, embed-path, video, audio, pdf, iframe.
pub(crate) fn strip_component_brackets(input: &str) -> String {
    const NAMES: [&str; 10] = [
        "TODO",
        "DONE",
        "table",
        "query",
        "embed",
        "embed-path",
        "video",
        "audio",
        "pdf",
        "iframe",
    ];
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut closer = ForwardFind::new("]]");
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{[[") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let name_start = at + 4;
        let Some(close) = closer.find(input, name_start) else {
            out.push_str(&input[at..at + 4]);
            at += 4;
            continue;
        };
        let name = &input[name_start..close];
        if NAMES.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            out.push_str("{{");
            out.push_str(name);
            at = close + 2;
        } else {
            out.push_str(&input[at..at + 4]);
            at += 4;
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Remove Roam-specific components nobody reads (`roamSpecificMarkupRe`):
/// `{{([[)?(name)(]])?.*?}}(})?` where the name is one of the known
/// widget names (case-sensitive). `.*?` stops at the first `}}`.
pub(crate) fn remove_roam_specific_markup(input: &str) -> String {
    const NAMES: [&str; 17] = [
        "POMO",
        "word-count",
        "date",
        "slider",
        "encrypt",
        "TaoOfRoam",
        "orphans",
        "count",
        "character-count",
        "comment-button",
        "streak",
        "attr-table",
        "mentions",
        "search",
        "roam/render",
        "roam/css",
        "calc",
    ];
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut closer = ForwardFind::new("}}");
    let mut at = 0usize;
    'scan: while at < bytes.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let mut cursor = at + 2;
        if input[cursor..].starts_with("[[") {
            cursor += 2;
        }
        for name in NAMES {
            if input[cursor..].starts_with(name) {
                let mut end = cursor + name.len();
                if input[end..].starts_with("]]") {
                    end += 2;
                }
                // `.*?}}` — first closing braces after the name.
                if let Some(close) = closer.find(input, end) {
                    let mut stop = close + 2;
                    // `(\})?` — one extra brace may follow.
                    if input[stop..].starts_with('}') {
                        stop += 1;
                    }
                    at = stop;
                    continue 'scan;
                }
            }
        }
        // Nothing matched at this `{{`; the source expression retries one
        // character forward, which matters for `{{{date}}}`-style input.
        out.push_str(&input[at..at + 1]);
        at += 1;
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Remove Roam style references (`styleReferenceRe`): `[[.class]]` and
/// `#.rm-hide` shapes, with the whitespace in front of them. A dotted
/// page name styles the block in Roam; it means nothing in a vault.
pub(crate) fn remove_style_references(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut bracket = ForwardFind::new("]");
    let mut at = 0usize;
    while at < bytes.len() {
        // `\s*` — take the whitespace run in front of a reference.
        let ws_start = at;
        let mut probe = at;
        while probe < bytes.len() && (bytes[probe] as char).is_whitespace() {
            probe += 1;
        }
        if input[probe..].starts_with("[[.") {
            if let Some(close) = bracket.find(input, probe + 3) {
                if input[close..].starts_with("]]") {
                    at = close + 2;
                    continue;
                }
            }
        } else if input[probe..].starts_with("#.") {
            let mut end = probe + 2;
            while end < bytes.len() {
                let c = input[end..].chars().next().unwrap();
                if c.is_whitespace() || c == '[' || c == ']' || c == '#' {
                    break;
                }
                end += c.len_utf8();
            }
            if end > probe + 2 {
                at = end;
                continue;
            }
        }
        // No reference here: keep the whitespace run and move on.
        out.push_str(&input[ws_start..probe]);
        at = probe;
        if at < bytes.len() {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Rewrite bare `#tags` through `visit(before, tag)`. `before` is the
/// start of the string or the one whitespace character in front of the
/// `#`. The tag excludes whitespace and the punctuation set the source
/// expression excludes, including the supplementary-punctuation blocks.
pub(crate) fn scan_bare_tags(
    input: &str,
    mut visit: impl FnMut(&str, &str) -> Option<String>,
) -> String {
    fn is_tag_char(c: char) -> bool {
        if c.is_whitespace() {
            return false;
        }
        if matches!(c, '\u{2000}'..='\u{206F}' | '\u{2E00}'..='\u{2E7F}') {
            return false;
        }
        !matches!(
            c,
            '\'' | '!'
                | '"'
                | '#'
                | '$'
                | '%'
                | '&'
                | '('
                | ')'
                | '*'
                | '+'
                | ','
                | '.'
                | ':'
                | ';'
                | '<'
                | '='
                | '>'
                | '?'
                | '@'
                | '^'
                | '`'
                | '{'
                | '|'
                | '}'
                | '~'
                | '['
                | ']'
                | '\\'
        )
    }

    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] != b'#' {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let boundary = at == 0
            || (input[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_whitespace()));
        let mut end = at + 1;
        while end < bytes.len() {
            let c = input[end..].chars().next().unwrap();
            if !is_tag_char(c) {
                break;
            }
            end += c.len_utf8();
        }
        let tag = &input[at + 1..end];
        if boundary && !tag.is_empty() {
            // `before` is the start of the string or the one whitespace
            // character in front of the `#` (sliced by its own width, so a
            // multi-byte space survives). The scan already wrote that
            // whitespace; take it back before writing the match.
            let before_start = match input[..at].chars().next_back() {
                Some(prev) if prev.is_whitespace() => at - prev.len_utf8(),
                _ => at,
            };
            if before_start < at {
                out.truncate(out.len() - (at - before_start));
            }
            let whole = &input[before_start..end];
            match visit(whole, tag) {
                Some(text) => out.push_str(&text),
                None => out.push_str(whole),
            }
            at = end;
        } else {
            out.push('#');
            at += 1;
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Longest title with brackets in it that is looked up: every opener of a
/// deep nest looks up its own, and hashing them unbounded was quadratic.
const MAX_NESTED_TITLE_BYTES: usize = 4096;

/// Rewrite every `[[name]]` through `visit(whole, component_guard, name)`.
/// `component_guard` is true when `{{` sits immediately before the
/// brackets (a component argument, not a page reference) — the whole match
/// is then left alone and the scan resumes after it. Names cannot span a
/// newline (the source `.*?` cannot). A name ends at the first `]]`, unless
/// `is_page` knows the balanced one (`[[[[Claim]] - text]]`).
pub(crate) fn scan_wikilinks(
    input: &str,
    is_page: impl Fn(&str) -> bool,
    mut visit: impl FnMut(&str, bool, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let balanced = matching_pairs(input, "[[", "]]");
    // Shared closer and newline searches: per-opener searches of the rest
    // of the block were quadratic over many unclosed `[[`.
    let mut closer = ForwardFind::new("]]");
    let mut newline = ForwardFind::new("\n");
    let mut crosses_line =
        |from: usize, close: usize| newline.find(input, from).is_some_and(|nl| nl < close);
    let mut at = 0usize;
    while at + 2 <= bytes.len() {
        // A `{{` immediately before `[[` opens a component head: the whole
        // `{{[[name]]` is one match the rewrite leaves alone.
        if input[at..].starts_with("{{[[") {
            if let Some(close) = closer.find(input, at + 4) {
                if !crosses_line(at + 4, close) {
                    out.push_str(&input[at..close + 2]);
                    at = close + 2;
                    continue;
                }
            }
            // No closed head here: hand the braces on and retry at the `[`.
            out.push_str("{{");
            at += 2;
            continue;
        }
        if !input[at..].starts_with("[[") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let Some(close) = closer.find(input, at + 2) else {
            out.push_str(&input[at..at + 2]);
            at += 2;
            continue;
        };
        if crosses_line(at + 2, close) {
            // The name would cross a line; the source expression cannot
            // match here. Keep one bracket and retry from the next byte.
            out.push('[');
            at += 1;
            continue;
        }
        let close = balanced
            .get(&at)
            .copied()
            .filter(|full| {
                *full > close
                    && full - at <= MAX_NESTED_TITLE_BYTES
                    && is_page(&input[at + 2..*full])
            })
            .unwrap_or(close);
        let name = &input[at + 2..close];
        let whole = &input[at..close + 2];
        match visit(whole, false, name) {
            Some(text) => out.push_str(&text),
            None => out.push_str(whole),
        }
        at = close + 2;
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Rewrite `[alias]([[target]])` shapes through `visit(whole, alias,
/// target)`; returning `None` keeps the match.
pub(crate) fn scan_aliased_wikilinks(
    input: &str,
    mut visit: impl FnMut(&str, &str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    // Shared searches: walking to the next bracket, `]])` or newline per
    // `[` was quadratic over many of them.
    let mut bracket = ForwardFind::any_byte(b"[]");
    let mut target_close = ForwardFind::new("]])");
    let mut newline = ForwardFind::new("\n");
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] != b'[' {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let close = bracket.find(input, at + 1).filter(|p| bytes[*p] == b']');
        let Some(close) = close else {
            out.push('[');
            at += 1;
            continue;
        };
        if !input[close..].starts_with("]([[") {
            out.push('[');
            at += 1;
            continue;
        }
        let target_start = close + 4;
        // Shortest target ending right before `]])`, on one line.
        let target_end = target_close
            .find(input, target_start)
            .filter(|end| newline.find(input, target_start).is_none_or(|nl| nl > *end));
        let Some(target_end) = target_end else {
            out.push('[');
            at += 1;
            continue;
        };
        let alias = &input[at + 1..close];
        let target = &input[target_start..target_end];
        match visit(&input[at..target_end + 3], alias, target) {
            Some(text) => out.push_str(&text),
            None => out.push_str(&input[at..target_end + 3]),
        }
        at = target_end + 3;
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// An embed of a wikilink: `{{embed: [[page]]}}` and its bracketed and
/// `embed-path` spellings. `visit` receives the whole match and the
/// embedded wikilink text (including its brackets).
pub(crate) fn scan_embed_of_wikilink(
    input: &str,
    mut visit: impl FnMut(&str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut scan = EmbedScan::new("[[", "]]");
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match embed_wikilink_at(input, at, &mut scan) {
            Some((end, link)) => {
                let whole = &input[at..end];
                match visit(whole, link) {
                    Some(text) => out.push_str(&text),
                    None => out.push_str(whole),
                }
                at = end;
            }
            None => {
                // Retry one character forward, as the source expression does.
                out.push_str(&input[at..at + 1]);
                at += 1;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Searches shared by every embed match over one input. Each step of
/// the match is "the first X at or after a position", so answers carry
/// over between `{{`: searching the rest of the block per `{{` was
/// quadratic over many unclosed embeds.
struct EmbedScan {
    brace: ForwardFind<'static>,
    opener: ForwardFind<'static>,
    closer: ForwardFind<'static>,
    newline: ForwardFind<'static>,
}

impl EmbedScan {
    fn new(opener: &'static str, closer: &'static str) -> Self {
        Self {
            brace: ForwardFind::any_byte(b"{}"),
            opener: ForwardFind::new(opener),
            closer: ForwardFind::new(closer),
            newline: ForwardFind::new("\n"),
        }
    }
}

/// `(match end, opener start, closer start)` of
/// `{{[{0,2}embed[^{}]*?OPEN(.*?)CLOSE[^{}]*?}}` starting at `at` (which
/// points at `{{`). The skips around the reference may cross newlines but
/// not braces; the reference itself stays on one line.
fn embed_at(input: &str, at: usize, scan: &mut EmbedScan) -> Option<(usize, usize, usize)> {
    let mut cursor = at + 2;
    let brackets = (input[cursor..].chars().take_while(|c| *c == '[').count()).min(2);
    cursor += brackets;
    if !input[cursor..].starts_with("embed") {
        return None;
    }
    cursor += "embed".len();
    // First opener with no brace crossed.
    let open = scan.opener.find(input, cursor)?;
    if scan.brace.find(input, cursor).is_some_and(|b| b < open) {
        return None;
    }
    let close = scan.closer.find(input, open + 2)?;
    if scan
        .newline
        .find(input, open + 2)
        .is_some_and(|nl| nl < close)
    {
        return None;
    }
    // Then `}}` before any other brace.
    let brace = scan.brace.find(input, close + 2)?;
    input[brace..]
        .starts_with("}}")
        .then_some((brace + 2, open, close))
}

/// `(match end, wikilink)` of `{{[{0,2}embed[^{}]*?(\[\[.*?\]\])[^{}]*?}}`.
fn embed_wikilink_at<'a>(
    input: &'a str,
    at: usize,
    scan: &mut EmbedScan,
) -> Option<(usize, &'a str)> {
    let (end, open, close) = embed_at(input, at, scan)?;
    Some((end, &input[open..close + 2]))
}

/// An embed of a block: `{{embed: ((uid))}}`. `visit` receives the whole
/// match and the embedded id.
pub(crate) fn scan_embed_of_uid(
    input: &str,
    mut visit: impl FnMut(&str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut scan = EmbedScan::new("((", "))");
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match embed_uid_at(input, at, &mut scan) {
            Some((end, uid)) => {
                let whole = &input[at..end];
                match visit(whole, uid) {
                    Some(text) => out.push_str(&text),
                    None => out.push_str(whole),
                }
                at = end;
            }
            None => {
                // Retry one character forward, as the source expression does.
                out.push_str(&input[at..at + 1]);
                at += 1;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// `(match end, uid)` of `{{[{0,2}embed[^{}]*?\(\((.*?)\)\)[^{}]*?}}`.
fn embed_uid_at<'a>(input: &'a str, at: usize, scan: &mut EmbedScan) -> Option<(usize, &'a str)> {
    let (end, open, close) = embed_at(input, at, scan)?;
    Some((end, &input[open + 2..close]))
}

/// Rewrite `{{...video...http...youtu...}}` players into plain embeds of
/// the link (`![](link)`), the way a video the destination app embeds from
/// a URL is written. Everything stays on one line.
pub(crate) fn replace_youtube_players(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut scan = YoutubeScan::new();
    let mut at = 0usize;
    while at < input.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match youtube_at(input, at, &mut scan) {
            Some((end, url)) => {
                out.push_str("![](");
                out.push_str(url);
                out.push(')');
                at = end;
            }
            None => {
                // Retry one character forward, as the source expression does.
                out.push_str(&input[at..at + 1]);
                at += 1;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

fn find_word(from: usize, to: usize, word: &str, input: &str) -> Option<usize> {
    let mut probe = from;
    while probe + word.len() <= to {
        if input[probe..].starts_with(word) {
            let before_ok = probe == 0 || !input[..probe].chars().next_back().is_some_and(is_word);
            let after = input[probe + word.len()..].chars().next();
            if before_ok && !after.is_some_and(is_word) {
                return Some(probe);
            }
        }
        probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
    }
    None
}

/// Left word boundary only (`\bword` with no right `\b`).
fn find_word_left(from: usize, to: usize, word: &str, input: &str) -> Option<usize> {
    let mut probe = from;
    while probe + word.len() <= to {
        if input[probe..].starts_with(word) {
            let before_ok = probe == 0 || !input[..probe].chars().next_back().is_some_and(is_word);
            if before_ok {
                return Some(probe);
            }
        }
        probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
    }
    None
}

/// Searches shared by every `youtube_at` call over one input. Each step
/// of the match is "the first X at or after a position on this line", so
/// earlier answers carry over: without this, every `{{` rescanned the
/// rest of its line, which was quadratic on a long line of them.
struct YoutubeScan {
    newline: ForwardFind<'static>,
    open: ForwardFind<'static>,
    close: ForwardFind<'static>,
    video: SearchMemo,
    http: SearchMemo,
    youtu: SearchMemo,
}

impl YoutubeScan {
    fn new() -> Self {
        Self {
            newline: ForwardFind::new("\n"),
            open: ForwardFind::new("{{"),
            close: ForwardFind::new("}}"),
            video: SearchMemo::new(),
            http: SearchMemo::new(),
            youtu: SearchMemo::new(),
        }
    }
}

/// `(match end, url)` of `{{.*?\bvideo\b.*?(\bhttp.*?\byoutu.*?)}}`,
/// everything on one line and inside one component: past a `}}` or another
/// `{{` it would take in whatever stands before the player.
fn youtube_at<'a>(input: &'a str, at: usize, scan: &mut YoutubeScan) -> Option<(usize, &'a str)> {
    let line_end = scan.newline.find(input, at).unwrap_or(input.len());
    let video = scan.video.find(at, line_end, |from| {
        find_word(from, line_end, "video", input)
    })?;
    // `\bhttp`: a word boundary in front of `http`.
    let http = scan.http.find(video + "video".len(), line_end, |from| {
        find_word_left(from, line_end, "http", input)
    })?;
    let youtu = scan.youtu.find(http, line_end, |from| {
        find_word_left(from, line_end, "youtu", input)
    })?;
    let close = scan.close.find(input, at + 2).filter(|c| *c < line_end)?;
    if youtu > close || scan.open.find(input, at + 2).is_some_and(|o| o < youtu) {
        return None;
    }
    Some((close + 2, &input[http..close]))
}

/// Rewrite `![](https://twitter.com/...)`-style status links: a tweet URL
/// becomes an embed of itself. One that is already a link's target
/// (`](url)`, `<url>`) stays.
pub(crate) fn replace_tweets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut at = 0usize;
    while at < input.len() {
        let starts = input[at..].starts_with("https://") || input[at..].starts_with("http://");
        if !starts {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let is_target = input[..at].ends_with("](") || input[..at].ends_with('<');
        match tweet_at(input, at).filter(|_| !is_target) {
            Some(end) => {
                out.push_str("![](");
                out.push_str(&input[at..end]);
                out.push(')');
                at = end;
            }
            None => {
                let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
                out.push_str(&input[at..at + step]);
                at += step;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// Match end of
/// `https?://twitter\.com/(?:#!\/)?\w+/status/\d+(?:\?[\w=&-]+)?` at `at`.
fn tweet_at(input: &str, at: usize) -> Option<usize> {
    let mut cursor = at
        + if input[at..].starts_with("https://") {
            8
        } else {
            7
        };
    if !input[cursor..].starts_with("twitter.com/") {
        return None;
    }
    cursor += "twitter.com/".len();
    if input[cursor..].starts_with("#!/") {
        cursor += 3;
    }
    let user_len = input[cursor..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .count();
    if user_len == 0 {
        return None;
    }
    cursor += user_len;
    if !input[cursor..].starts_with("/status/") {
        return None;
    }
    cursor += "/status/".len();
    let digits = input[cursor..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    cursor += digits;
    if input[cursor..].starts_with('?') {
        let query_len = input[cursor + 1..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '=' | '&' | '-'))
            .count();
        if query_len > 0 {
            cursor += 1 + query_len;
        }
    }
    Some(cursor)
}

/// `__text__` becomes `*text*` and `^^text^^` becomes `==text==`
/// (reference emphasis and highlight spells the destination rewrites).
/// The inner text is the shortest run on one line. Marks inside a link, a
/// block reference or a URL are part of its name.
pub(crate) fn convert_emphasis(input: &str) -> String {
    let bolded = convert_pair(input, "__", "*");
    convert_pair(&bolded, "^^", "==")
}

/// The `(start, end)` ranges of links, link targets, block references and
/// bare URLs, in order and without overlap.
fn link_spans(input: &str, marker: &str) -> Vec<(usize, usize)> {
    let brackets = matching_pairs(input, "[[", "]]");
    let parens = matching_pairs(input, "(", ")");
    let bytes = input.as_bytes();
    let mut spans = Vec::new();
    let mut at = 0usize;
    while at < bytes.len() {
        let rest = &bytes[at..];
        let end = if rest.starts_with(b"[[") {
            brackets.get(&at).map(|close| close + 2)
        } else if rest.starts_with(b"](") {
            parens.get(&(at + 1)).map(|close| close + 1)
        } else if rest.starts_with(b"((") {
            block_id_end(input, at + 2).map(|close| close + 2)
        } else if rest.starts_with(b"https://") || rest.starts_with(b"http://") {
            Some(url_end(input, at, marker))
        } else {
            None
        };
        match end {
            Some(end) => {
                spans.push((at, end));
                at = end;
            }
            None => at += 1,
        }
    }
    spans
}

/// End of the bare URL at `at`: up to whitespace, a delimiter, or a `)` it
/// did not open.
fn url_end(input: &str, at: usize, marker: &str) -> usize {
    let mut depth = 0usize;
    let len = input[at..]
        .find(|c: char| match c {
            '(' => {
                depth += 1;
                false
            }
            ')' if depth == 0 => true,
            ')' => {
                depth -= 1;
                false
            }
            _ => c.is_whitespace() || matches!(c, '<' | '>' | '"' | '[' | ']' | '{' | '}'),
        })
        .unwrap_or(input.len() - at);
    // `__https://e.com/x__`: a mark at the end without a partner in the URL
    // closes the emphasis around it.
    let url = input[at..at + len].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    if url.ends_with(marker) && url.matches(marker).count() % 2 == 1 {
        return at + url.len() - marker.len();
    }
    at + len
}

fn convert_pair(input: &str, marker: &str, replacement: &str) -> String {
    if !input.contains(marker) {
        return input.to_string();
    }
    let spans = link_spans(input, marker);
    // The position after the link that covers `pos`, or after one character.
    let next = |pos: usize| {
        let index = spans.partition_point(|(_, end)| *end <= pos);
        match spans.get(index) {
            Some((start, end)) if *start <= pos => *end,
            _ => pos + input[pos..].chars().next().map_or(1, |c| c.len_utf8()),
        }
    };
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    // One shared newline search: finding the line end per marker was
    // quadratic on a long line of markers.
    let mut newline = ForwardFind::new("\n");
    let mut at = 0usize;
    while at + marker.len() <= bytes.len() {
        if !input[at..].starts_with(marker) {
            let end = next(at);
            out.push_str(&input[at..end]);
            at = end;
            continue;
        }
        // `(.+?)` — at least one character, no newline.
        let line_end = newline
            .find(input, at + marker.len())
            .unwrap_or(input.len());
        let mut close = None;
        // Skip the one required inner character by its UTF-8 width: a
        // fixed `+ 1` landed inside `😀` in `__😀__` and the slice panicked.
        let mut probe = next(at + marker.len());
        while probe + marker.len() <= line_end {
            if input[probe..].starts_with(marker) {
                close = Some(probe);
                break;
            }
            probe = next(probe);
        }
        match close {
            Some(close) => {
                out.push_str(replacement);
                out.push_str(&input[at + marker.len()..close]);
                out.push_str(replacement);
                at = close + marker.len();
            }
            None => {
                out.push_str(&input[at..at + marker.len()]);
                at += marker.len();
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// A media player pointing at a URL: `{{video: ...}}`, `{{[[audio]]: ...}}`
/// and friends. `visit` receives the whole match, the component name, and
/// the URL (`mediaComponentRe`, case-insensitive).
pub(crate) fn scan_media_components(
    input: &str,
    mut visit: impl FnMut(&str, &str, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match media_at(input, at) {
            Some((end, name, url)) => {
                let whole = &input[at..end];
                match visit(whole, name, url) {
                    Some(text) => out.push_str(&text),
                    None => out.push_str(whole),
                }
                at = end;
            }
            None => {
                // Retry one character forward, as the source expression does.
                out.push_str(&input[at..at + 1]);
                at += 1;
            }
        }
    }
    out.push_str(&input[at.min(input.len())..]);
    out
}

/// `(match end, name, url)` of
/// `{{[{0,2}(video|audio|pdf|iframe)]{0,2}:\s*(https?://[^\s{}]+)\s*}}`.
fn media_at(input: &str, at: usize) -> Option<(usize, &str, &str)> {
    let mut cursor = at + 2;
    let open_brackets = (input[cursor..].chars().take_while(|c| *c == '[').count()).min(2);
    cursor += open_brackets;
    let name = ["video", "audio", "pdf", "iframe"].iter().find(|n| {
        input[cursor..]
            .get(..n.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(n))
    })?;
    let name = *name;
    cursor += name.len();
    let close_brackets = (input[cursor..].chars().take_while(|c| *c == ']').count()).min(2);
    cursor += close_brackets;
    if !input[cursor..].starts_with(':') {
        return None;
    }
    cursor += 1;
    let ws: usize = input[cursor..]
        .chars()
        .take_while(|c: &char| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    cursor += ws;
    if !(input[cursor..].starts_with("https://") || input[cursor..].starts_with("http://")) {
        return None;
    }
    let url_len: usize = input[cursor..]
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '{' && *c != '}')
        .map(char::len_utf8)
        .sum();
    if url_len == 0 {
        return None;
    }
    let url_end = cursor + url_len;
    let url = &input[cursor..url_end];
    let mut tail = url_end;
    let tail_ws: usize = input[tail..]
        .chars()
        .take_while(|c: &char| c.is_whitespace())
        .map(char::len_utf8)
        .sum();
    tail += tail_ws;
    if !input[tail..].starts_with("}}") {
        return None;
    }
    Some((tail + 2, name, url))
}

/// Whether a URL names a media file an element can play directly
/// (`mediaFileRe`, case-insensitive): `.mp4`, `.webm`, `.ogv`, `.mov`,
/// `.m4v` before a `?` or the end.
pub(crate) fn is_media_file_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    [".mp4", ".webm", ".ogv", ".mov", ".m4v"].iter().any(|ext| {
        lower.match_indices(ext).any(|(at, _)| {
            at + ext.len() == lower.len() || lower[at + ext.len()..].starts_with('?')
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_block_reference_uids() {
        assert_eq!(
            extract_block_reference_uids("((P68pRja7i))"),
            vec!["P68pRja7i"]
        );
        assert_eq!(
            extract_block_reference_uids("see ((abc123)) and also ((def456)) for context"),
            vec!["abc123", "def456"]
        );
        assert_eq!(
            extract_block_reference_uids("plain text with no refs"),
            Vec::<String>::new()
        );
        assert_eq!(extract_block_reference_uids("(())"), Vec::<String>::new());
        assert_eq!(extract_block_reference_uids("(( ))"), Vec::<String>::new());
        assert_eq!(
            extract_block_reference_uids("[Block Alias](((JF3iFJPKu)))"),
            vec!["JF3iFJPKu"]
        );
        assert_eq!(
            extract_block_reference_uids("{{[[embed]]: ((sHQRa0Wan))}}"),
            vec!["sHQRa0Wan"]
        );
        assert_eq!(
            extract_block_reference_uids(
                "A very long ((and interesting)) quote collapsed and one ((open)) also one with regular ((xNaGTlLLA))."
            ),
            vec!["and interesting", "open", "xNaGTlLLA"]
        );
        assert_eq!(
            extract_block_reference_uids("{{[[roam/render]]:((5juEDRY_n))}}"),
            vec!["5juEDRY_n"]
        );
        assert_eq!(
            extract_block_reference_uids("((abc-def_123))"),
            vec!["abc-def_123"]
        );
        // Roam ids may begin or end with a hyphen, and one that does must
        // not run on into the next reference.
        assert_eq!(
            extract_block_reference_uids("((-Xy12345a)) and ((abcdefgh-)) then ((P68pRja7i))"),
            vec!["-Xy12345a", "abcdefgh-", "P68pRja7i"]
        );
        // Other content needs a word character on both inside edges.
        assert_eq!(
            extract_block_reference_uids("((- an aside)) ((an aside -))"),
            Vec::<String>::new()
        );
        assert_eq!(extract_block_reference_uids("((a))"), vec!["a"]);
        assert_eq!(extract_block_reference_uids("((1234))"), vec!["1234"]);
        assert_eq!(extract_block_reference_uids("(((nested)))"), vec!["nested"]);
        assert_eq!(
            extract_block_reference_uids("((wrap [[page]] inside))"),
            vec!["wrap [[page]] inside"]
        );
    }

    #[test]
    fn block_ids_are_nine_word_characters() {
        assert!(looks_like_block_id("abc123def"));
        assert!(looks_like_block_id("a-b_c-d-e"));
        assert!(!looks_like_block_id("abc"));
        assert!(!looks_like_block_id("abcdefghij"));
        assert!(!looks_like_block_id("a b c d e"));
        assert!(!looks_like_block_id("((x))"));
    }

    #[test]
    fn block_refs_are_replaced_left_to_right() {
        let out = scan_block_refs("see ((abc)) and ((def))", |whole, uid| {
            Some(format!("<{uid}>{whole}"))
        });
        assert_eq!(out, "see <abc>((abc)) and <def>((def))");
        // Adjacent matches do not overlap.
        assert_eq!(
            extract_block_reference_uids("((one))((two))((three))"),
            vec!["one", "two", "three"]
        );
    }

    #[test]
    fn component_brackets_go_for_known_names_only() {
        assert_eq!(
            strip_component_brackets("{{[[TODO]]}} a task"),
            "{{TODO}} a task"
        );
        assert_eq!(
            strip_component_brackets("{{[[query]]: {and: [[A]]}}}"),
            "{{query: {and: [[A]]}}}"
        );
        assert_eq!(strip_component_brackets("{{[[kanban]]}}"), "{{[[kanban]]}}");
        assert_eq!(
            strip_component_brackets("{{[[video]]: https://e.com}}"),
            "{{video: https://e.com}}"
        );
        assert_eq!(
            strip_component_brackets("{{[[unknown]]}}"),
            "{{[[unknown]]}}"
        );
        assert_eq!(
            strip_component_brackets("{{[[embed]]: ((x))}}"),
            "{{embed: ((x))}}"
        );
    }

    #[test]
    fn roam_specific_widgets_are_removed() {
        assert_eq!(remove_roam_specific_markup("{{word-count}} x"), " x");
        assert_eq!(remove_roam_specific_markup("a {{date: 2021}} b"), "a  b");
        assert_eq!(remove_roam_specific_markup("{{roam/css}}"), "");
        assert_eq!(remove_roam_specific_markup("{{[[search]]}}"), "");
        // An unknown component stays.
        assert_eq!(remove_roam_specific_markup("{{kanban}}"), "{{kanban}}");
        // An extra closing brace goes too.
        assert_eq!(remove_roam_specific_markup("{{orphans}}}"), "");
        // No closing braces: left as it is.
        assert_eq!(remove_roam_specific_markup("{{date"), "{{date");
    }

    #[test]
    fn style_references_go_and_content_stays() {
        assert_eq!(remove_style_references("Content #.rm-hide"), "Content");
        assert_eq!(
            remove_style_references("**Components** #.rm-grid"),
            "**Components**"
        );
        assert_eq!(
            remove_style_references("before [[.bp3-card]] after"),
            "before after"
        );
        assert_eq!(remove_style_references("[[.--]]"), "");
        assert_eq!(remove_style_references("a #.rm-one #.rm-two b"), "a b");
        // An ordinary tag is not a style reference.
        assert_eq!(
            remove_style_references("keep #marketing"),
            "keep #marketing"
        );
    }

    /// `${before}[[${tag}]]` — the reference replacement keeps the one
    /// whitespace character in front of the tag.
    fn keep_before(whole: &str, tag: &str) -> Option<String> {
        let before = &whole[..whole.len() - 1 - tag.len()];
        Some(format!("{before}[[{tag}]]"))
    }

    #[test]
    fn bare_tags_are_found_and_rewritten() {
        let out = scan_bare_tags("#one #two", keep_before);
        assert_eq!(out, "[[one]] [[two]]");
        let out = scan_bare_tags("filed under #marketing", keep_before);
        assert_eq!(out, "filed under [[marketing]]");
        // No digit-only rewrite happens here; the caller decides.
        let out = scan_bare_tags("in #2021", |whole, tag| {
            if tag.chars().all(|c| c.is_ascii_digit()) {
                Some(whole.to_string())
            } else {
                Some(format!("[[{tag}]]"))
            }
        });
        assert_eq!(out, "in #2021");
        // Punctuation ends a tag.
        let out = scan_bare_tags("#stop, comma", keep_before);
        assert_eq!(out, "[[stop]], comma");
        // Not preceded by a boundary.
        let out = scan_bare_tags("abc#tag", |_, tag| Some(format!("[[{tag}]]")));
        assert_eq!(out, "abc#tag");
    }

    #[test]
    fn wikilinks_pass_component_guards() {
        let seen = std::cell::RefCell::new(Vec::new());
        let out = scan_wikilinks(
            "a [[x]] {{[[y]]}} [[z/w]]",
            |_| false,
            |_, guard, name| {
                seen.borrow_mut().push((guard, name.to_string()));
                Some(format!("[[<{name}>]]"))
            },
        );
        // The component head `{{[[y]]}}` is one match the scanner leaves
        // alone; it never reaches the rewrite.
        assert_eq!(out, "a [[<x>]] {{[[y]]}} [[<z/w>]]");
        assert_eq!(
            *seen.borrow(),
            vec![(false, "x".into()), (false, "z/w".into())]
        );
        // A name cannot cross a newline; a later link still converts.
        let out = scan_wikilinks(
            "[[a\nb]] [[c]]",
            |_| false,
            |_, _, name| Some(format!("[[{name}!]]")),
        );
        assert_eq!(out, "[[a\nb]] [[c!]]");
    }

    #[test]
    fn aliased_wikilinks_are_found() {
        let out = scan_aliased_wikilinks("[shown]([[Real Page]])", |_, alias, target| {
            Some(format!("[[{target}|{alias}]]"))
        });
        assert_eq!(out, "[[Real Page|shown]]");
        let out = scan_aliased_wikilinks(
            "[first]([[A Page]]) and [second]([[B Page]])",
            |_, alias, target| Some(format!("[[{target}|{alias}]]")),
        );
        assert_eq!(out, "[[A Page|first]] and [[B Page|second]]");
        // No `]([[` after the alias: not an aliased link.
        assert_eq!(
            scan_aliased_wikilinks("[plain bracket] not a link", |_, a, t| Some(format!(
                "[[{t}|{a}]]"
            ))),
            "[plain bracket] not a link"
        );
    }

    #[test]
    fn embeds_are_found_in_both_shapes() {
        assert_eq!(
            scan_embed_of_wikilink("{{embed: [[testing]]}}", |_, link| Some(format!("!{link}"))),
            "![[testing]]"
        );
        assert_eq!(
            scan_embed_of_wikilink("{{[[embed]]: [[testing]]}}", |_, link| Some(format!(
                "!{link}"
            ))),
            "![[testing]]"
        );
        assert_eq!(
            scan_embed_of_wikilink("{{embed-path: [[testing]]}}", |_, link| Some(format!(
                "!{link}"
            ))),
            "![[testing]]"
        );
        // No wikilink inside: no match.
        assert_eq!(
            scan_embed_of_wikilink("{{embed: ((uid1))}}", |_, _| Some("X".to_string())),
            "{{embed: ((uid1))}}"
        );
        assert_eq!(
            scan_embed_of_uid("{{embed: ((abc123))}}", |_, uid| Some(format!(
                "![[{uid}]]"
            ))),
            "![[abc123]]"
        );
        assert_eq!(
            scan_embed_of_uid("{{[[embed]]: ((abc123))}}", |_, uid| Some(format!(
                "![[{uid}]]"
            ))),
            "![[abc123]]"
        );
    }

    #[test]
    fn youtube_players_become_plain_embeds() {
        assert_eq!(
            replace_youtube_players("{{[[video]]: https://www.youtube.com/watch?v=abc}}"),
            "![](https://www.youtube.com/watch?v=abc)"
        );
        assert_eq!(
            replace_youtube_players("{{video: watch https://youtu.be/x now}}"),
            "![](https://youtu.be/x now)"
        );
        // No youtu link: left alone.
        assert_eq!(
            replace_youtube_players("{{video: https://e.com/x.mp4}}"),
            "{{video: https://e.com/x.mp4}}"
        );
    }

    #[test]
    fn tweet_links_become_plain_embeds() {
        assert_eq!(
            replace_tweets("see https://twitter.com/user/status/123?x=1 end"),
            "see ![](https://twitter.com/user/status/123?x=1) end"
        );
        assert_eq!(
            replace_tweets("http://twitter.com/#!/a_user/status/9"),
            "![](http://twitter.com/#!/a_user/status/9)"
        );
        assert_eq!(
            replace_tweets("https://example.com/status/1"),
            "https://example.com/status/1"
        );
    }

    #[test]
    fn emphasis_and_highlight_convert() {
        assert_eq!(convert_emphasis("__italic__"), "*italic*");
        assert_eq!(convert_emphasis("^^highlight^^"), "==highlight==");
        assert_eq!(convert_emphasis("a __b__ c __d__"), "a *b* c *d*");
        // Unclosed: left alone.
        assert_eq!(convert_emphasis("__italic"), "__italic");
        assert_eq!(convert_emphasis("__a\nb__"), "__a\nb__");
        // A multi-byte first inner character used to panic the slice.
        assert_eq!(convert_emphasis("__😀__"), "*😀*");
        assert_eq!(convert_emphasis("^^日本^^"), "==日本==");
    }

    #[test]
    fn media_components_are_found() {
        let out = scan_media_components("{{[[video]]: https://e.com/a.mp4}}", |_, name, url| {
            Some(format!("{name}:{url}"))
        });
        assert_eq!(out, "video:https://e.com/a.mp4");
        let out = scan_media_components("{{audio: https://e.com/talk.mp3}}", |_, name, url| {
            Some(format!("{name}:{url}"))
        });
        assert_eq!(out, "audio:https://e.com/talk.mp3");
        // Not a media component.
        assert_eq!(
            scan_media_components("{{query: https://e.com}}", |_, _, _| Some("X".into())),
            "{{query: https://e.com}}"
        );
    }

    #[test]
    fn media_file_extensions_are_recognized() {
        assert!(is_media_file_url("https://e.com/clip.mp4"));
        assert!(is_media_file_url("https://e.com/clip.MOV"));
        assert!(is_media_file_url("https://e.com/clip.webm?token=x"));
        assert!(!is_media_file_url("https://e.com/clip.mp4a"));
        assert!(!is_media_file_url("https://e.com/page"));
    }

    #[test]
    fn emphasis_marks_in_links_and_urls_stay() {
        for text in [
            "https://docs.python.org/3/reference/datamodel.html#object.__init__",
            "[[__init__]] and [[a ^^b^^ c]]",
            "[docs](https://e.com/a__b__c) [file](a__b__c.md)",
            "((ab__cdefg)) and ((xy__zabcd))",
            "https://e.com/a__b and https://e.com/c__d",
        ] {
            assert_eq!(convert_emphasis(text), text);
        }
        // Emphasis around and beside a link still converts.
        assert_eq!(
            convert_emphasis("__see [[__init__]] now__ and __[[A]]__"),
            "*see [[__init__]] now* and *[[A]]*"
        );
        assert_eq!(
            convert_emphasis("__https://e.com/x__ ^^https://e.com/x^^."),
            "*https://e.com/x* ==https://e.com/x==."
        );
        assert_eq!(
            convert_emphasis("[__label__](https://e.com/x__y)__z__"),
            "[*label*](https://e.com/x__y)*z*"
        );
    }

    #[test]
    fn tweet_urls_that_are_a_link_target_stay() {
        for text in [
            "[t](https://twitter.com/a/status/12)",
            "<https://twitter.com/a/status/12>",
        ] {
            assert_eq!(replace_tweets(text), text);
        }
    }

    #[test]
    fn a_video_player_does_not_swallow_what_stands_before_it() {
        assert_eq!(
            replace_youtube_players("{{embed: ((abc))}} {{video: https://youtu.be/x}}"),
            "{{embed: ((abc))}} ![](https://youtu.be/x)"
        );
        assert_eq!(
            replace_youtube_players("{{embed: [[B]]}} and {{[[video]]: https://youtu.be/z}} tail"),
            "{{embed: [[B]]}} and ![](https://youtu.be/z) tail"
        );
        assert_eq!(
            replace_youtube_players("{{video: https://vimeo.com/1}} {{video: https://youtu.be/x}}"),
            "{{video: https://vimeo.com/1}} ![](https://youtu.be/x)"
        );
    }
}
