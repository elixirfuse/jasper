//! Hand-rolled matchers for the Roam markup a block string can contain:
//! block references, component names, embeds, tags, style references,
//! media players, and emphasis the destination vault spells differently.
//!
//! The reference implementation drives these with regular expressions;
//! this crate carries no regex engine (matching the repo's precedent for
//! bounded hand-written parsers over untrusted vault input), so each
//! pattern is scanned directly with the same left-to-right, non-overlapping,
//! shortest-match semantics as the source expressions.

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

/// The ids of every `((uid))` shape in `input`, in order
/// (`extractBlockReferenceUIDs`). The reference expression is
/// `\(\(\b(.*?)\b\)\)`: the content must begin and end on a word
/// character, and the match is the shortest one that does.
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
        let mut matched = None;
        if wordy_start {
            let mut probe = start + 1;
            while probe < bytes.len() {
                if input[probe..].starts_with("))") {
                    let end = probe;
                    if input[start..end].chars().next_back().is_some_and(is_word) {
                        matched = Some(end);
                        break;
                    }
                }
                probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
            }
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
        let mut probe = at + 1;
        let mut close = None;
        while probe < bytes.len() {
            match bytes[probe] {
                b'[' => break,
                b']' => {
                    close = Some(probe);
                    break;
                }
                _ => probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8()),
            }
        }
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
        let mut uid_end = None;
        let mut probe = uid_start;
        while probe < bytes.len() {
            if input[probe..].starts_with(")))") {
                uid_end = Some(probe);
                break;
            }
            if bytes[probe] == b'\n' {
                break;
            }
            probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
        }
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
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{[[") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let name_start = at + 4;
        let Some(rel_close) = input[name_start..].find("]]") else {
            out.push_str(&input[at..at + 4]);
            at += 4;
            continue;
        };
        let close = name_start + rel_close;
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
                if let Some(rel) = input[end..].find("}}") {
                    let mut stop = end + rel + 2;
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
    let mut at = 0usize;
    while at < bytes.len() {
        // `\s*` — take the whitespace run in front of a reference.
        let ws_start = at;
        let mut probe = at;
        while probe < bytes.len() && (bytes[probe] as char).is_whitespace() {
            probe += 1;
        }
        if input[probe..].starts_with("[[.") {
            if let Some(close_rel) = input[probe + 3..].find(']') {
                let close = probe + 3 + close_rel;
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

/// Rewrite every `[[name]]` through `visit(whole, component_guard, name)`.
/// `component_guard` is true when `{{` sits immediately before the
/// brackets (a component argument, not a page reference) — the whole match
/// is then left alone and the scan resumes after it. Names cannot span a
/// newline (the source `.*?` cannot).
pub(crate) fn scan_wikilinks(
    input: &str,
    mut visit: impl FnMut(&str, bool, &str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut at = 0usize;
    while at + 2 <= bytes.len() {
        // A `{{` immediately before `[[` opens a component head: the whole
        // `{{[[name]]` is one match the rewrite leaves alone.
        if input[at..].starts_with("{{[[") {
            if let Some(rel) = input[at + 4..].find("]]") {
                let close = at + 4 + rel;
                if !input[at + 4..close].contains('\n') {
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
        let Some(rel) = input[at + 2..].find("]]") else {
            out.push_str(&input[at..at + 2]);
            at += 2;
            continue;
        };
        let close = at + 2 + rel;
        if input[at + 2..close].contains('\n') {
            // The name would cross a line; the source expression cannot
            // match here. Keep one bracket and retry from the next byte.
            out.push('[');
            at += 1;
            continue;
        }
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
    let mut at = 0usize;
    while at < bytes.len() {
        if bytes[at] != b'[' {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        let mut probe = at + 1;
        let mut close = None;
        while probe < bytes.len() {
            match bytes[probe] {
                b'[' => break,
                b']' => {
                    close = Some(probe);
                    break;
                }
                _ => probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8()),
            }
        }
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
        let mut target_end = None;
        let mut probe = target_start;
        while probe < bytes.len() {
            if input[probe..].starts_with("]])") {
                target_end = Some(probe);
                break;
            }
            if bytes[probe] == b'\n' {
                break;
            }
            probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
        }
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
    let mut at = 0usize;
    while at < bytes.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match embed_wikilink_at(input, at) {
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

/// `(match end, wikilink)` of `{{[{0,2}embed[^{}]*?(\[\[.*?\]\])[^{}]*?}}`
/// starting at `at` (which points at `{{`). The skips between the parts
/// may cross newlines but not braces.
fn embed_wikilink_at(input: &str, at: usize) -> Option<(usize, &str)> {
    let bytes = input.as_bytes();
    let mut cursor = at + 2;
    let brackets = (input[cursor..].chars().take_while(|c| *c == '[').count()).min(2);
    cursor += brackets;
    if !input[cursor..].starts_with("embed") {
        return None;
    }
    cursor += "embed".len();
    // First `[[` with no brace crossed.
    let mut link = None;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'{' | b'}' => return None,
            _ if input[cursor..].starts_with("[[") => {
                let rel = input[cursor + 2..].find("]]")?;
                let close = cursor + 2 + rel;
                if !input[cursor + 2..close].contains('\n') {
                    link = Some((cursor, close + 2));
                }
                break;
            }
            _ => cursor += input[cursor..].chars().next().map_or(1, |c| c.len_utf8()),
        }
    }
    let (link_start, link_end) = link?;
    let mut cursor = link_end;
    while cursor < bytes.len() {
        if input[cursor..].starts_with("}}") {
            return Some((cursor + 2, &input[link_start..link_end]));
        }
        match bytes[cursor] {
            b'{' | b'}' => return None,
            _ => cursor += input[cursor..].chars().next().map_or(1, |c| c.len_utf8()),
        }
    }
    None
}

/// An embed of a block: `{{embed: ((uid))}}`. `visit` receives the whole
/// match and the embedded id.
pub(crate) fn scan_embed_of_uid(
    input: &str,
    mut visit: impl FnMut(&str, &str) -> Option<String>,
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
        match embed_uid_at(input, at) {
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
fn embed_uid_at(input: &str, at: usize) -> Option<(usize, &str)> {
    let bytes = input.as_bytes();
    let mut cursor = at + 2;
    let brackets = (input[cursor..].chars().take_while(|c| *c == '[').count()).min(2);
    cursor += brackets;
    if !input[cursor..].starts_with("embed") {
        return None;
    }
    cursor += "embed".len();
    let mut uid_span = None;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'{' | b'}' => return None,
            _ if input[cursor..].starts_with("((") => {
                let rel = input[cursor + 2..].find("))")?;
                let close = cursor + 2 + rel;
                if !input[cursor + 2..close].contains('\n') {
                    uid_span = Some((cursor + 2, close));
                }
                break;
            }
            _ => cursor += input[cursor..].chars().next().map_or(1, |c| c.len_utf8()),
        }
    }
    let (uid_start, uid_end) = uid_span?;
    let mut cursor = uid_end + 2;
    while cursor < bytes.len() {
        if input[cursor..].starts_with("}}") {
            return Some((cursor + 2, &input[uid_start..uid_end]));
        }
        match bytes[cursor] {
            b'{' | b'}' => return None,
            _ => cursor += input[cursor..].chars().next().map_or(1, |c| c.len_utf8()),
        }
    }
    None
}

/// Rewrite `{{...video...http...youtu...}}` players into plain embeds of
/// the link (`![](link)`), the way a video the destination app embeds from
/// a URL is written. Everything stays on one line.
pub(crate) fn replace_youtube_players(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut at = 0usize;
    while at < input.len() {
        if !input[at..].starts_with("{{") {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        match youtube_at(input, at) {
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

/// `(match end, url)` of `{{.*?\bvideo\b.*?(\bhttp.*?\byoutu.*?)}}`,
/// everything on one line.
fn youtube_at(input: &str, at: usize) -> Option<(usize, &str)> {
    let line_end = input[at..]
        .find('\n')
        .map(|rel| at + rel)
        .unwrap_or(input.len());
    let video = find_word(at, line_end, "video", input)?;
    let after_video = video + "video".len();
    // `\bhttp` — a word boundary in front of `http`.
    let mut http = None;
    let mut probe = after_video;
    while probe + 4 <= line_end {
        if input[probe..].starts_with("http") {
            let before_ok = probe == 0 || !input[..probe].chars().next_back().is_some_and(is_word);
            if before_ok {
                http = Some(probe);
                break;
            }
        }
        probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
    }
    let http = http?;
    let youtu = find_word_left(http, line_end, "youtu", input)?;
    let mut close = youtu + "youtu".len();
    while close + 2 <= line_end {
        if input[close..].starts_with("}}") {
            return Some((close + 2, &input[http..close]));
        }
        close += input[close..].chars().next().map_or(1, |c| c.len_utf8());
    }
    None
}

/// Rewrite `![](https://twitter.com/...)`-style status links: a tweet URL
/// becomes an embed of itself.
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
        match tweet_at(input, at) {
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
/// The inner text is the shortest run on one line.
pub(crate) fn convert_emphasis(input: &str) -> String {
    let bolded = convert_pair(input, "__", "*");
    convert_pair(&bolded, "^^", "==")
}

fn convert_pair(input: &str, marker: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut at = 0usize;
    while at + marker.len() <= bytes.len() {
        if !input[at..].starts_with(marker) {
            let step = input[at..].chars().next().map_or(1, |c| c.len_utf8());
            out.push_str(&input[at..at + step]);
            at += step;
            continue;
        }
        // `(.+?)` — at least one character, no newline.
        let line_end = input[at + marker.len()..]
            .find('\n')
            .map(|rel| at + marker.len() + rel)
            .unwrap_or(input.len());
        let mut close = None;
        let mut probe = at + marker.len() + 1;
        while probe + marker.len() <= line_end {
            if input[probe..].starts_with(marker) {
                close = Some(probe);
                break;
            }
            probe += input[probe..].chars().next().map_or(1, |c| c.len_utf8());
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
    let ws = input[cursor..]
        .chars()
        .take_while(|c: &char| c.is_whitespace())
        .count();
    cursor += ws;
    if !(input[cursor..].starts_with("https://") || input[cursor..].starts_with("http://")) {
        return None;
    }
    let url_len = input[cursor..]
        .chars()
        .take_while(|c| !c.is_whitespace() && *c != '{' && *c != '}')
        .count();
    if url_len == 0 {
        return None;
    }
    let url_end = cursor + url_len;
    let url = &input[cursor..url_end];
    let mut tail = url_end;
    let tail_ws = input[tail..]
        .chars()
        .take_while(|c: &char| c.is_whitespace())
        .count();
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
        // `\b` requires a word character on the inside edge of the parens.
        assert_eq!(
            extract_block_reference_uids("((-abc))"),
            Vec::<String>::new()
        );
        assert_eq!(
            extract_block_reference_uids("((abc-))"),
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
        let out = scan_bare_tags("#stop, comma", |w, t| keep_before(w, t));
        assert_eq!(out, "[[stop]], comma");
        // Not preceded by a boundary.
        let out = scan_bare_tags("abc#tag", |_, tag| Some(format!("[[{tag}]]")));
        assert_eq!(out, "abc#tag");
    }

    #[test]
    fn wikilinks_pass_component_guards() {
        let seen = std::cell::RefCell::new(Vec::new());
        let out = scan_wikilinks("a [[x]] {{[[y]]}} [[z/w]]", |_, guard, name| {
            seen.borrow_mut().push((guard, name.to_string()));
            Some(format!("[[<{name}>]]"))
        });
        // The component head `{{[[y]]}}` is one match the scanner leaves
        // alone; it never reaches the rewrite.
        assert_eq!(out, "a [[<x>]] {{[[y]]}} [[<z/w>]]");
        assert_eq!(
            *seen.borrow(),
            vec![(false, "x".into()), (false, "z/w".into())]
        );
        // A name cannot cross a newline; a later link still converts.
        let out = scan_wikilinks("[[a\nb]] [[c]]", |_, _, name| Some(format!("[[{name}!]]")));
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
}
