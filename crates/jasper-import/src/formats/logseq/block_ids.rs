//! Block ids: `id::` lines become `^anchor` anchors, and `((block-ref))`
//! mentions become resolved links (port of `block-ids.ts`).

use super::codescope::code_mask;
use super::properties::is_dropped_block_property_line;
use crate::markdown_output::markdown_fence_lines;
use crate::scan::ForwardFind;
use std::collections::{HashMap, HashSet};

/// A block whose id a `((ref))` can point at.
#[derive(Debug, Clone)]
pub(crate) struct BlockRefTarget {
    pub page: String,
    pub short_id: String,
    pub text: String,
}

/// A block id defined in the note (`DefinedId`).
#[derive(Debug, Clone)]
pub(crate) struct DefinedId {
    pub uuid: String,
    pub short_id: String,
    /// The first line of the block without its list, task, heading, or
    /// quote marker; empty for a code block.
    pub text: String,
}

const MAX_LINK_TEXT: usize = 100;
const MAX_REF_DEPTH: usize = 4;
/// Block expansions one reference's display text may spend.
const MAX_REF_EXPANSIONS: usize = 256;

/// `^\s*(?:[-*+]|\d+\.)\s`
fn is_block_start(line: &str) -> bool {
    let indented = line.trim_start_matches([' ', '\t']);
    let mut chars = indented.chars();
    match chars.next() {
        Some('-') | Some('*') | Some('+') => chars.next().is_some_and(|c| c == ' ' || c == '\t'),
        Some('0'..='9') => {
            let rest = &indented[indented.chars().take_while(|c| c.is_ascii_digit()).count()..];
            rest.starts_with(". ") || rest.starts_with(".\t")
        }
        _ => false,
    }
}

/// `^(?:\s*[-*+]\s+)?[`~]{3}` — the bullet group is all-or-nothing, so
/// a bare indented fence does not start a block.
fn fence_block_start(line: &str) -> bool {
    if fence_at_start(line) {
        return true;
    }
    let rest = line.trim_start_matches([' ', '\t']);
    match rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        Some(after) => fence_at_start(after),
        None => false,
    }
}

/// `` `[`~]{3} `` at the very start.
fn fence_at_start(line: &str) -> bool {
    let first = match line.chars().next() {
        Some(c @ ('`' | '~')) => c,
        _ => return false,
    };
    line.chars().take_while(|c| *c == first).count() >= 3
}

/// Strip one list marker plus the whitespace after it.
fn strip_list_space(rest: &str) -> &str {
    for marker in ["- ", "* ", "+ "] {
        if let Some(after) = rest.strip_prefix(marker) {
            return after;
        }
    }
    rest
}

/// `^(\s*)(?:- )?id:: ?([0-9a-fA-F-]{6,})\s*$`
fn parse_id_line(line: &str) -> Option<(&str, &str)> {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let indent = &line[..indent_len];
    let rest = line[indent_len..].trim_end_matches([' ', '\t']);
    let rest = rest.strip_prefix("- ").unwrap_or(rest);
    let value = rest.strip_prefix("id::")?;
    let value = value.strip_prefix(' ').unwrap_or(value);
    if value.is_empty()
        || !value.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
        || value.chars().count() < 6
    {
        return None;
    }
    Some((indent, value))
}

fn shorten_id(uuid: &str) -> String {
    let base: String = uuid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(6)
        .collect();
    if base.is_empty() {
        "ref".to_string()
    } else {
        base
    }
}

/// `^\s*(?:[-*+]|\d+\.)\s` removed from the line's start.
fn strip_block_start(line: &str) -> String {
    let stripped = line.trim_start_matches([' ', '\t']);
    let mut chars = stripped.chars();
    match chars.next() {
        Some('-') | Some('*') | Some('+') => {
            if let Some(after) = stripped[1..].strip_prefix([' ', '\t']) {
                return after.to_string();
            }
        }
        Some('0'..='9') => {
            let digits = stripped.chars().take_while(|c| c.is_ascii_digit()).count();
            if let Some(after) = stripped[digits..].strip_prefix(". ") {
                return after.to_string();
            }
        }
        _ => {}
    }
    line.to_string()
}

fn is_heading_after_marker(text: &str) -> bool {
    let trimmed = text.trim_start_matches([' ', '\t']);
    let bare = trimmed.strip_prefix("- ").unwrap_or(trimmed);
    let bare = bare.trim_start_matches([' ', '\t']);
    let hashes = bare.chars().take_while(|c| *c == '#').count();
    (1..=6).contains(&hashes) && bare[hashes..].chars().next().is_some_and(|c| c == ' ')
}

fn is_bullet_heading(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    trimmed
        .strip_prefix("- ")
        .map(|after| {
            let after = after.trim_start_matches([' ', '\t']);
            let hashes = after.chars().take_while(|c| *c == '#').count();
            (1..=6).contains(&hashes) && after[hashes..].chars().next().is_some_and(|c| c == ' ')
        })
        .unwrap_or(false)
}

fn is_fence_only_line(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let rest = strip_list_space(rest);
    let first = match rest.chars().next() {
        Some(c @ ('`' | '~')) => c,
        _ => return false,
    };
    let run = rest.chars().take_while(|c| *c == first).count();
    run >= 3 && rest.chars().skip(run).all(|c| c == ' ' || c == '\t')
}

/// The first line of a block without its list, task, heading, or quote
/// marker; empty for a code block.
fn block_content(line: &str) -> String {
    let content = strip_block_start(line);
    // `^\s*\[.\]\s+` checkbox.
    let trimmed = content.trim_start_matches([' ', '\t']);
    let content = if trimmed.len() >= 4
        && trimmed.starts_with('[')
        && trimmed.as_bytes()[2] == b']'
        && matches!(trimmed.as_bytes()[3], b' ' | b'\t')
    {
        trimmed[4..].to_string()
    } else {
        content
    };
    // `^\s*#{1,6}\s+` heading.
    let trimmed = content.trim_start_matches([' ', '\t']);
    let hashes = trimmed.chars().take_while(|c| *c == '#').count();
    let content = if (1..=6).contains(&hashes)
        && trimmed[hashes..]
            .chars()
            .next()
            .is_some_and(|c| c == ' ' || c == '\t')
    {
        trimmed[hashes..]
            .trim_start_matches([' ', '\t'])
            .to_string()
    } else {
        content
    };
    // `^\s*>\s*(?:\[![\w-]+\][+-]?\s*)?` quote, with optional callout.
    let trimmed = content.trim_start_matches([' ', '\t']);
    let content = if let Some(after) = trimmed.strip_prefix('>') {
        let mut after = after.trim_start_matches([' ', '\t']);
        if let Some(rest) = after.strip_prefix("[!") {
            if let Some(close) = rest.find(']') {
                let tag = &rest[..close];
                let tag_ok = !tag.is_empty()
                    && tag
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
                if tag_ok {
                    let mut tail = &rest[close + 1..];
                    if matches!(tail.chars().next(), Some('+') | Some('-')) {
                        tail = &tail[1..];
                    }
                    after = tail.trim_start_matches([' ', '\t']);
                }
            }
        }
        after.to_string()
    } else {
        content
    };
    let starts_fence = matches!(content.chars().next(), Some('`') | Some('~'))
        && content
            .chars()
            .take_while(|c| *c == content.chars().next().unwrap())
            .count()
            >= 3;
    if starts_fence {
        String::new()
    } else {
        content
    }
}

fn make_unique(candidate: &str, used: &mut HashSet<String>) -> String {
    if used.insert(candidate.to_string()) {
        return candidate.to_string();
    }
    let mut i = 1;
    while used.contains(&format!("{candidate}-{i}")) {
        i += 1;
    }
    let result = format!("{candidate}-{i}");
    used.insert(result.clone());
    result
}

/// Attach `^short-id` anchors where each `id::` line sits.
pub(crate) fn attach_block_ids(content: &str) -> (String, Vec<DefinedId>) {
    let lines: Vec<&str> = content.split('\n').collect();
    let fenced = markdown_fence_lines(content);
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut ids: Vec<DefinedId> = Vec::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut last_content_index: isize = -1;
    let mut block_start_index: isize = -1;

    for (line_index, line) in lines.iter().enumerate() {
        let line = *line;
        if fenced[line_index] {
            if fence_block_start(line) {
                block_start_index = out.len() as isize;
            }
            if !line.trim().is_empty() {
                last_content_index = out.len() as isize;
            }
            out.push(line.to_string());
            continue;
        }
        if let Some((indent, uuid)) = parse_id_line(line) {
            if last_content_index >= 0 {
                let short_id = make_unique(&shorten_id(uuid), &mut used);
                let target_index = last_content_index as usize;
                let text_line = if block_start_index >= 0 {
                    out[block_start_index as usize].clone()
                } else {
                    out[target_index].clone()
                };
                ids.push(DefinedId {
                    uuid: uuid.to_string(),
                    short_id: short_id.clone(),
                    text: block_content(&text_line),
                });
                let target = out[target_index].clone();
                if !target.trim_end().ends_with(&format!("^{short_id}")) {
                    // A fence anchor must follow the fence, not become
                    // part of it.
                    if is_fence_only_line(&target) {
                        out.push(format!("{indent}^{short_id}"));
                        last_content_index = out.len() as isize - 1;
                    }
                    // Heading anchors belong on the following line.
                    else if is_heading_after_marker(&target) {
                        if is_bullet_heading(&target) {
                            out.push(format!("{indent}^{short_id}"));
                        } else {
                            out.push(format!("^{short_id}"));
                        }
                        last_content_index = out.len() as isize - 1;
                    } else {
                        out[target_index] = format!("{} ^{short_id}", target.trim_end());
                    }
                }
            }
            continue;
        }
        let dropped = is_dropped_block_property_line(line);
        // A block without a bullet (`## Title`) has its properties at the
        // margin too; those belong to it and start nothing.
        let block_start = is_block_start(line)
            || (!dropped && line.chars().next().is_some_and(|c| !c.is_whitespace()));
        if block_start {
            block_start_index = out.len() as isize;
        }
        if dropped {
            // The line is removed later and an anchor on it would go too,
            // so the block's last kept line stays the target. A block that
            // starts with one has no line to anchor yet.
            if block_start {
                last_content_index = -1;
            }
        } else if !line.trim().is_empty() {
            last_content_index = out.len() as isize;
        }
        out.push(line.to_string());
    }

    (out.join("\n"), ids)
}

/// One reference match among the four shapes the reference regex knows.
struct ReferenceMatch {
    start: usize,
    end: usize,
    label: Option<String>,
    labelled: Option<String>,
    embedded: Option<String>,
    page: Option<String>,
    bare: String,
}

/// `closers`: the last `))` and the last `]]` in `text` (see
/// `replace_references`).
fn find_reference(text: &str, closers: (Option<usize>, Option<usize>)) -> Option<ReferenceMatch> {
    let bytes = text.as_bytes();
    // Every shape but the labelled one needs a `))` or `]]` closer ahead
    // of it. Without these bounds each unclosed `((` searched the rest of
    // the note for one, so a note of them was quadratic.
    let (last_paren_close, last_bracket_close) = closers;
    let closer_after = |last: Option<usize>, at: usize| last.is_some_and(|last| last >= at);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(m) = try_labelled(text, i) {
                return Some(m);
            }
        }
        // Byte-slice prefix checks: the scan walks bytes, and slicing
        // `text[i..]` mid-character would panic.
        if bytes[i..].starts_with(b"{{embed")
            && (closer_after(last_paren_close, i) || closer_after(last_bracket_close, i))
        {
            if let Some(m) = try_embed(text, i) {
                return Some(m);
            }
        }
        if bytes[i] == b'('
            && bytes.get(i + 1) == Some(&b'(')
            && closer_after(last_paren_close, i + 2)
        {
            if let Some(m) = try_bare(text, i) {
                return Some(m);
            }
        }
        i += 1;
    }
    None
}

/// `[label](((uuid)))`; the label may hold inline code spans.
fn try_labelled(text: &str, start: usize) -> Option<ReferenceMatch> {
    let bytes = text.as_bytes();
    let mut i = start + 1;
    let mut label = String::new();
    while i < bytes.len() {
        let c = bytes[i];
        // `](((uuid)))`?
        if c == b']' && text[i + 1..].starts_with("(((") {
            let uuid_start = i + 4;
            let mut j = uuid_start;
            while j < bytes.len() && bytes[j] != b'(' && bytes[j] != b')' {
                j += 1;
            }
            if j > uuid_start && text[j..].starts_with(")))") {
                return Some(ReferenceMatch {
                    start,
                    end: j + 3,
                    label: Some(label),
                    labelled: Some(text[uuid_start..j].to_string()),
                    embedded: None,
                    page: None,
                    bare: text[uuid_start..j].to_string(),
                });
            }
            return None;
        }
        if c == b'`' {
            // `` `[^`\n]*` ``
            let close = text[i + 1..].find(['`', '\n']).map(|p| p + i + 1)?;
            if bytes.get(close) == Some(&b'`') {
                label.push_str(&text[i..=close]);
                i = close + 1;
                continue;
            }
            return None;
        }
        if c == b'[' || c == b']' || c == b'\n' {
            return None;
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        label.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    None
}

/// Block ids are UUIDs (36 bytes), so a longer `((...))` can never resolve
/// and is left as written either way. Bounding the closer search keeps a
/// note of `((` sharing one far `))` from rescanning the note per opener.
const MAX_REF_ID_BYTES: usize = 256;
/// Same bound for an embedded page name (a file name is at most 255 bytes;
/// a `title::` can be longer, so this is generous).
const MAX_EMBED_PAGE_BYTES: usize = 4096;

/// `needle` in the first `max` bytes of `hay` plus the needle itself.
fn find_within(hay: &str, needle: &str, max: usize) -> Option<usize> {
    let mut end = hay.len().min(max + needle.len());
    while !hay.is_char_boundary(end) {
        end -= 1;
    }
    hay[..end].find(needle)
}

/// `{{embed ((uuid))}}` or `{{embed [[page]]}}`.
fn try_embed(text: &str, start: usize) -> Option<ReferenceMatch> {
    let rest = &text[start + "{{embed".len()..];
    let ws_len = rest.len() - rest.trim_start_matches([' ', '\t']).len();
    if ws_len == 0 {
        return None;
    }
    let body = &rest[ws_len..];
    if let Some(after) = body.strip_prefix("((") {
        let end = find_within(after, "))", MAX_REF_ID_BYTES)?;
        let uuid = &after[..end];
        if uuid.contains('(') || uuid.contains(')') {
            return None;
        }
        if !after[end..].starts_with("))}}") {
            return None;
        }
        let total = "{{embed".len() + ws_len + 2 + end + 4;
        return Some(ReferenceMatch {
            start,
            end: start + total,
            label: None,
            labelled: None,
            embedded: Some(uuid.to_string()),
            page: None,
            bare: uuid.to_string(),
        });
    }
    if let Some(after) = body.strip_prefix("[[") {
        let end = find_within(after, "]]", MAX_EMBED_PAGE_BYTES)?;
        let page = &after[..end];
        if !after[end..].starts_with("]]}}") {
            return None;
        }
        let total = "{{embed".len() + ws_len + 2 + end + 4;
        return Some(ReferenceMatch {
            start,
            end: start + total,
            label: None,
            labelled: None,
            embedded: None,
            page: Some(page.to_string()),
            bare: String::new(),
        });
    }
    None
}

/// `((uuid))`.
fn try_bare(text: &str, start: usize) -> Option<ReferenceMatch> {
    let after = &text[start + 2..];
    let end = find_within(after, "))", MAX_REF_ID_BYTES)?;
    let uuid = &after[..end];
    if uuid.is_empty() || uuid.contains('(') || uuid.contains(')') {
        return None;
    }
    Some(ReferenceMatch {
        start,
        end: start + 2 + end + 2,
        label: None,
        labelled: None,
        embedded: None,
        page: None,
        bare: uuid.to_string(),
    })
}

fn block_link(target: &BlockRefTarget, display: &str) -> String {
    if display.is_empty() {
        format!("[[{}#^{}]]", target.page, target.short_id)
    } else {
        format!("[[{}#^{}|{}]]", target.page, target.short_id, display)
    }
}

fn block_text(
    uuid: &str,
    index: &HashMap<String, BlockRefTarget>,
    path: &mut HashSet<String>,
    budget: &mut usize,
) -> String {
    let text = match index.get(uuid) {
        Some(target) if !target.text.is_empty() => target.text.clone(),
        _ => return String::new(),
    };
    // The depth limit alone still lets a block that references the next
    // one k times expand k^MAX_REF_DEPTH times (60 refs per block took
    // seconds, 200 took hours); the shared budget caps the total. The
    // result is cut to MAX_LINK_TEXT characters anyway, so expansions
    // past the budget could never have shown.
    if path.contains(uuid) || path.len() >= MAX_REF_DEPTH || *budget == 0 {
        return String::new();
    }
    *budget -= 1;
    path.insert(uuid.to_string());
    let expanded =
        replace_references(&text, &mut |whole,
                                        label,
                                        _labelled,
                                        embedded,
                                        page,
                                        bare| {
            if let Some(label) = label {
                return label;
            }
            if page.is_some() {
                return whole.to_string();
            }
            let next = embedded.or(Some(bare)).unwrap_or_default();
            block_text(next.trim(), index, path, budget)
        });
    path.remove(uuid);
    link_text(&expanded)
}

pub(crate) fn resolve_block_refs(content: &str, index: &HashMap<String, BlockRefTarget>) -> String {
    // A note can mention the same block thousands of times; its display
    // text depends only on the uuid, so expand it once.
    let mut displays: HashMap<String, String> = HashMap::new();
    replace_references(content, &mut |whole,
                                      label,
                                      labelled,
                                      embedded,
                                      page,
                                      bare| {
        if let Some(page) = page {
            return format!("![[{page}]]");
        }
        let uuid = labelled
            .clone()
            .or_else(|| embedded.clone())
            .or_else(|| Some(bare.clone()))
            .unwrap_or_default();
        let Some(target) = index.get(uuid.trim()) else {
            return whole.to_string();
        };
        if embedded.is_some() {
            return format!("!{}", block_link(target, ""));
        }
        let display = if let Some(label) = label {
            link_text(&label)
        } else {
            displays
                .entry(uuid.trim().to_string())
                .or_insert_with(|| {
                    let mut budget = MAX_REF_EXPANSIONS;
                    block_text(uuid.trim(), index, &mut HashSet::new(), &mut budget)
                })
                .clone()
        };
        block_link(target, &display)
    })
}

/// Only a label may hold inline code; any other code is an example and
/// stays as written.
/// `(whole, label, labelled uuid, embedded uuid, embed page, bare uuid)`
/// of one reference replacement.
type RefReplacer<'a> = &'a mut dyn FnMut(
    &str,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
) -> String;

fn replace_references(text: &str, replace: RefReplacer<'_>) -> String {
    if !text.contains("((") && !text.contains("{{embed") {
        return text.to_string();
    }
    let mask = code_mask(text);
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    // Located once per text, as offsets into the remainder each search
    // sees: searching for them per reference was quadratic again.
    let last_paren_close = text.rfind("))");
    let last_bracket_close = text.rfind("]]");
    let closers_from = |cursor: usize| {
        (
            last_paren_close.and_then(|at| at.checked_sub(cursor)),
            last_bracket_close.and_then(|at| at.checked_sub(cursor)),
        )
    };
    while let Some(offset) = find_reference(&text[cursor..], closers_from(cursor)) {
        let start = cursor + offset.start;
        let end = cursor + offset.end;
        out.push_str(&text[cursor..start]);
        let in_code = if offset.label.is_some() {
            mask.get(start).copied().unwrap_or(false) || mask.get(end - 1).copied().unwrap_or(false)
        } else {
            mask[start..end].iter().any(|c| *c)
        };
        if in_code {
            out.push_str(&text[start..end]);
        } else {
            out.push_str(&replace(
                &text[start..end],
                offset.label.clone(),
                offset.labelled.clone(),
                offset.embedded.clone(),
                offset.page.clone(),
                offset.bare.clone(),
            ));
        }
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// A wikilink shows its display text literally and ends it at a bracket
/// or pipe.
fn link_text(markdown: &str) -> String {
    let mut text = strip_cloze_embed_markers(markdown);
    text = strip_remaining_markers(&text);
    text = strip_embed_wikilinks(&text);
    text = strip_image_links(&text);
    text = collapse_wikilinks(&text);
    text = strip_md_links(&text);
    text = strip_emphasis(&text);
    text = text
        .chars()
        .map(|c| if matches!(c, '[' | ']' | '|') { ' ' } else { c })
        .collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = text.trim().to_string();
    if text.chars().count() <= MAX_LINK_TEXT {
        return text;
    }
    let cut: String = text.chars().take(MAX_LINK_TEXT).collect();
    match cut.rfind(char::is_whitespace) {
        Some(idx) if idx > 0 => format!("{}\u{2026}", cut[..idx].trim_end()),
        _ => format!("{cut}\u{2026}"),
    }
}

/// `{{cloze X}}` / `{{embed X}}` keep X.
fn strip_cloze_embed_markers(text: &str) -> String {
    // ASCII-only lowering keeps byte offsets shared with the original:
    // Unicode lowering changes lengths (`İ` grows a byte) and panicked.
    let lower = text.to_ascii_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut closer = ForwardFind::new("}}");
    let mut i = 0usize;
    while i < bytes.len() {
        let rest_lower = &lower[i..];
        let keyword = ["{{cloze", "{{embed"]
            .into_iter()
            .find(|k| rest_lower.starts_with(k));
        if let Some(keyword) = keyword {
            let after = i + keyword.len();
            let ws = lower[after..].len() - lower[after..].trim_start_matches([' ', '\t']).len();
            if ws > 0 {
                if let Some(close) = closer.find(&lower, after).map(|p| p - after) {
                    out.push_str(&text[after..after + close]);
                    i = after + close + 2;
                    continue;
                }
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// Any other `{{...}}` drops.
fn strip_remaining_markers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut closer = ForwardFind::new("}}");
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with("{{") {
            if let Some(close) = closer.find(text, i).map(|p| p - i) {
                i += close + 2;
                continue;
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn strip_embed_wikilinks(text: &str) -> String {
    let mut out = String::new();
    let mut closer = ForwardFind::new("]]");
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with("![[") {
            if let Some(close) = closer.find(text, i + 3).map(|p| p - (i + 3)) {
                i += 3 + close + 2;
                continue;
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn strip_image_links(text: &str) -> String {
    // `![alt](url)` keeps the alt.
    let mut out = String::new();
    let mut bracket = ForwardFind::new("]");
    let mut paren = ForwardFind::new(")");
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with("![") {
            if let Some(close) = bracket.find(text, i + 2).map(|p| p - (i + 2)) {
                let at = i + 2 + close + 1;
                if text[at..].starts_with('(') {
                    if let Some(pclose) = paren.find(text, at + 1).map(|p| p - (at + 1)) {
                        out.push_str(&text[i + 2..i + 2 + close]);
                        i += 2 + close + 1 + 1 + pclose + 1;
                        continue;
                    }
                }
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// `[[target|display]]` (or a pipe-less `[[target]]`) keeps the display.
fn collapse_wikilinks(text: &str) -> String {
    let mut out = String::new();
    let mut closer = ForwardFind::new("]]");
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with("[[") {
            if let Some(close) = closer.find(text, i + 2).map(|p| p - (i + 2)) {
                let inner = &text[i + 2..i + 2 + close];
                let display = match inner.rfind('|') {
                    Some(idx) => &inner[idx + 1..],
                    None => inner,
                };
                if !display.is_empty() {
                    out.push_str(display);
                }
                i += 2 + close + 2;
                continue;
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn strip_md_links(text: &str) -> String {
    // `[label](url)` keeps the label.
    let mut out = String::new();
    let mut bracket = ForwardFind::new("]");
    let mut paren = ForwardFind::new(")");
    let mut i = 0usize;
    while i < text.len() {
        if text[i..].starts_with('[') {
            if let Some(close) = bracket.find(text, i).map(|p| p - i) {
                let at = i + close + 1;
                if text[at..].starts_with('(') {
                    if let Some(pclose) = paren.find(text, at + 1).map(|p| p - (at + 1)) {
                        out.push_str(&text[i + 1..i + close]);
                        i += close + 1 + 1 + pclose + 1;
                        continue;
                    }
                }
            }
        }
        let ch_len = text[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
        out.push_str(&text[i..i + ch_len]);
        i += ch_len;
    }
    out
}

fn strip_emphasis(text: &str) -> String {
    text.replace("**", "")
        .replace("==", "")
        .replace("~~", "")
        .replace('`', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(page: &str, short: &str, text: &str) -> (String, BlockRefTarget) {
        (
            format!("11111111-0000-4000-8000-{short}"),
            BlockRefTarget {
                page: page.to_string(),
                short_id: short.to_string(),
                text: text.to_string(),
            },
        )
    }

    #[test]
    fn shortens_ids() {
        assert_eq!(shorten_id("11111111-0000-4000-8000-000000000000"), "111111");
        assert_eq!(shorten_id("a1b2c3d4-e5f6"), "a1b2c3");
        assert_eq!(shorten_id("------"), "ref");
    }

    #[test]
    fn attaches_anchors_to_blocks() {
        let content = "- A claim\n  id:: 11111111-0000-4000-8000-000000000000\n- Next";
        let (out, ids) = attach_block_ids(content);
        assert_eq!(out, "- A claim ^111111\n- Next");
        assert_eq!(ids.len(), 1);
        assert_eq!(ids[0].text, "A claim");
    }

    #[test]
    fn anchors_after_fences_go_on_their_own_line() {
        let content = "- ```js\n  const x = 1;\n  ```\n  id:: 44444444-0000-4000-8000-000000000000";
        let (out, ids) = attach_block_ids(content);
        assert!(out.contains("  ```\n  ^444444"));
        assert_eq!(ids[0].text, "");
    }

    #[test]
    fn anchors_after_headings_go_on_their_own_line() {
        let content = "- # A heading\n  id:: 55555555-0000-4000-8000-000000000000";
        let (out, _) = attach_block_ids(content);
        assert_eq!(out, "- # A heading\n  ^555555");
    }

    #[test]
    fn duplicate_short_ids_get_suffixes() {
        let content = "- one\n  id:: aaaaaaa1-0000\n- two\n  id:: aaaaaaa2-0000";
        let (out, _) = attach_block_ids(content);
        assert!(out.contains("aaaaaa"));
        assert!(out.contains("aaaaaa-1"));
    }

    #[test]
    fn resolves_plain_and_labelled_refs() {
        let mut index = HashMap::new();
        let (uuid, t) = target("Page A", "111111", "A claim");
        index.insert(uuid, t);
        let out = resolve_block_refs(
            "see ((11111111-0000-4000-8000-111111)) and [label](((11111111-0000-4000-8000-111111)))",
            &index,
        );
        assert!(out.contains("[[Page A#^111111|A claim]]"));
        assert!(out.contains("[[Page A#^111111|label]]"));
    }

    #[test]
    fn unresolvable_refs_stay() {
        let index = HashMap::new();
        let out = resolve_block_refs("see ((11111111-0000-4000-8000-111111))", &index);
        assert_eq!(out, "see ((11111111-0000-4000-8000-111111))");
    }

    #[test]
    fn refs_inside_code_stay() {
        let mut index = HashMap::new();
        let (uuid, t) = target("Page A", "111111", "A claim");
        index.insert(uuid, t);
        let out = resolve_block_refs("keep `((11111111-0000-4000-8000-111111))` code", &index);
        assert_eq!(out, "keep `((11111111-0000-4000-8000-111111))` code");
    }

    #[test]
    fn embed_page_ref_becomes_embed_link() {
        let index = HashMap::new();
        let out = resolve_block_refs("{{embed [[Some Page]]}}", &index);
        assert_eq!(out, "![[Some Page]]");
    }

    #[test]
    fn link_text_collapses() {
        assert_eq!(
            link_text("A **bold** claim about [[Main Page]] with `code` and a [link](https://example.com)"),
            "A bold claim about Main Page with code and a link"
        );
    }

    #[test]
    fn link_text_truncates_long_text() {
        let long = "word ".repeat(40);
        let text = link_text(&long);
        assert!(text.ends_with('\u{2026}'));
        assert!(text.chars().count() <= MAX_LINK_TEXT + 1);
    }

    #[test]
    fn dropped_properties_before_the_id_do_not_take_the_anchor() {
        let content = "- parent\n  collapsed:: true\n  id:: 65a00000-0000-4000-8000-000000000000";
        let (out, ids) = attach_block_ids(content);
        assert_eq!(out, "- parent ^65a000\n  collapsed:: true");
        assert_eq!(ids[0].text, "parent");
        // A property that stays in the note is still the block's last line.
        let content = "- parent\n  custom:: x\n  id:: 65a00000-0000-4000-8000-000000000000";
        let (out, _) = attach_block_ids(content);
        assert_eq!(out, "- parent\n  custom:: x ^65a000");
        // Inside a fence a `key:: value` line is code, so the anchor
        // still goes after the fence.
        let content = "- ```\n  collapsed:: true\n  ```\n  collapsed:: true\n  id:: 65a00000-0000-4000-8000-000000000000";
        let (out, _) = attach_block_ids(content);
        assert!(
            out.ends_with("  ```\n  collapsed:: true\n  ^65a000"),
            "{out}"
        );
    }

    #[test]
    fn dropped_properties_of_a_block_without_a_bullet_keep_its_anchor() {
        let content = "Some text\ncollapsed:: true\nid:: 65a00000-0000-4000-8000-000000000000";
        let (out, ids) = attach_block_ids(content);
        assert_eq!(out, "Some text ^65a000\ncollapsed:: true");
        assert_eq!(ids[0].text, "Some text");
        let content = "## Title\ncollapsed:: true\nid:: 65a00000-0000-4000-8000-000000000000";
        let (out, ids) = attach_block_ids(content);
        assert_eq!(out, "## Title\ncollapsed:: true\n^65a000");
        assert_eq!(ids[0].text, "Title");
    }

    #[test]
    fn a_block_of_dropped_properties_does_not_give_its_id_to_the_block_before() {
        let content =
            "- before\n- collapsed:: true\n  id:: 65a00000-0000-4000-8000-000000000000\n- after";
        let (out, ids) = attach_block_ids(content);
        assert!(!out.contains('^'), "{out}");
        assert!(ids.is_empty());
    }
}
