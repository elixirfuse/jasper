use crate::buffer::TextBuffer;
use crate::security::{sanitize_identifier_text, sanitize_prose_text};

use super::inlines::parse_inlines;
use super::{BlockKind, DocumentBlock, DocumentIr};

/// Parses a `TextBuffer` into typed GPU blocks while skipping YAML frontmatter.
pub fn parse_document(buffer: &TextBuffer) -> DocumentIr {
    let total = buffer.line_count();
    let fm_lines = detect_frontmatter_lines(buffer, total);
    let closers = FenceCloseIndex::build(buffer, total);
    let mut blocks = Vec::new();
    let mut idx = fm_lines;

    while idx < total {
        let raw = buffer.line_str(idx).unwrap_or("");
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            idx += 1;
            continue;
        }
        if let Some((fence_char, fence_len, lang)) = parse_fence_open(raw) {
            if closers.has_closing_fence(idx, fence_char, fence_len) {
                let start = idx;
                idx += 1;
                let mut code_lines = Vec::new();
                while idx < total {
                    let candidate = buffer.line_str(idx).unwrap_or("");
                    if is_fence_close(candidate, fence_char, fence_len) {
                        idx += 1;
                        break;
                    }
                    code_lines.push(sanitize_prose_text(candidate));
                    idx += 1;
                }
                blocks.push(DocumentBlock {
                    line_range: start..idx,
                    kind: BlockKind::CodeFence {
                        language: sanitize_identifier_text(lang),
                        code: code_lines.join("\n"),
                    },
                });
                continue;
            }
        }
        if let Some((level, heading_text)) = parse_atx_heading(trimmed) {
            blocks.push(DocumentBlock {
                line_range: idx..idx + 1,
                kind: BlockKind::Heading {
                    level,
                    spans: parse_inlines(heading_text),
                },
            });
            idx += 1;
            continue;
        }
        if is_horizontal_rule(trimmed) {
            blocks.push(DocumentBlock {
                line_range: idx..idx + 1,
                kind: BlockKind::HorizontalRule,
            });
            idx += 1;
            continue;
        }
        if trimmed.starts_with('>') {
            let (block, next_idx) = parse_quote_or_callout(buffer, idx, total);
            blocks.push(block);
            idx = next_idx;
            continue;
        }
        if let Some((checked, indent, body)) = parse_task_item(raw) {
            blocks.push(DocumentBlock {
                line_range: idx..idx + 1,
                kind: BlockKind::TaskItem {
                    checked,
                    indent,
                    spans: parse_inlines(body),
                },
            });
            idx += 1;
            continue;
        }
        if let Some((ordered, number, indent, body)) = parse_list_item(raw) {
            blocks.push(DocumentBlock {
                line_range: idx..idx + 1,
                kind: BlockKind::ListItem {
                    ordered,
                    number,
                    indent,
                    spans: parse_inlines(body),
                },
            });
            idx += 1;
            continue;
        }

        let start = idx;
        let mut para_lines = vec![raw.trim_end()];
        idx += 1;
        while idx < total {
            let next_raw = buffer.line_str(idx).unwrap_or("");
            if starts_new_block(&closers, idx, next_raw) {
                break;
            }
            para_lines.push(next_raw.trim());
            idx += 1;
        }
        let joined = para_lines.join(" ");
        blocks.push(DocumentBlock {
            line_range: start..idx,
            kind: BlockKind::Paragraph {
                spans: parse_inlines(&joined),
            },
        });
    }

    DocumentIr {
        frontmatter_lines: fm_lines,
        blocks,
    }
}

fn starts_new_block(closers: &FenceCloseIndex, idx: usize, raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || parse_atx_heading(trimmed).is_some()
        || is_horizontal_rule(trimmed)
        || trimmed.starts_with('>')
        || parse_task_item(raw).is_some()
        || parse_list_item(raw).is_some()
    {
        return true;
    }
    if let Some((fence_char, fence_len, _)) = parse_fence_open(raw) {
        return closers.has_closing_fence(idx, fence_char, fence_len);
    }
    false
}

fn detect_frontmatter_lines(buffer: &TextBuffer, total: usize) -> usize {
    if total < 2 {
        return 0;
    }
    let first = buffer
        .line_str(0)
        .map(|s| s.strip_prefix('\u{feff}').unwrap_or(s).trim());
    if first != Some("---") {
        return 0;
    }
    for i in 1..total {
        let marker = buffer.line_str(i).map(str::trim);
        if marker == Some("---") || marker == Some("...") {
            return i + 1;
        }
    }
    0
}

fn parse_fence_open(line: &str) -> Option<(char, usize, &str)> {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return None;
    }
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let len = trimmed.chars().take_while(|&c| c == first).count();
    if len < 3 {
        return None;
    }
    let info = trimmed[len..].trim();
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, len, info))
}

/// Precomputed answer to "is there a closing fence after line `i`?".
///
/// A per-opener forward scan is O(N) each, so a note full of unclosed openers
/// (e.g. 40k lines of "```a") parsed in O(N^2) and froze the UI thread for
/// seconds. One reverse pass records, per fence char, the longest closing run
/// on any later line, making each query O(1) with identical results.
struct FenceCloseIndex {
    /// `[backtick, tilde]`: `max_after[c][i]` = longest closer run on lines `> i`.
    max_after: [Vec<usize>; 2],
}

impl FenceCloseIndex {
    fn build(buffer: &TextBuffer, total: usize) -> Self {
        let mut max_after = [vec![0usize; total], vec![0usize; total]];
        let mut running = [0usize; 2];
        for i in (0..total).rev() {
            max_after[0][i] = running[0];
            max_after[1][i] = running[1];
            if let Some((slot, run)) = buffer.line_str(i).and_then(closing_fence_run) {
                running[slot] = running[slot].max(run);
            }
        }
        Self { max_after }
    }

    fn has_closing_fence(&self, open_line: usize, fence_char: char, min_len: usize) -> bool {
        let Some(slot) = fence_slot(fence_char) else {
            return false;
        };
        self.max_after[slot]
            .get(open_line)
            .is_some_and(|&run| run >= min_len)
    }
}

fn fence_slot(fence_char: char) -> Option<usize> {
    match fence_char {
        '`' => Some(0),
        '~' => Some(1),
        _ => None,
    }
}

/// If `line` could close a fence, returns `(slot, run_len)`. Mirrors `is_fence_close`.
fn closing_fence_run(line: &str) -> Option<(usize, usize)> {
    let trimmed = line.trim_start();
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let first = trimmed.chars().next()?;
    let slot = fence_slot(first)?;
    let count = trimmed.chars().take_while(|&c| c == first).count();
    (count >= 3 && trimmed[count..].trim().is_empty()).then_some((slot, count))
}

fn is_fence_close(line: &str, fence_char: char, min_len: usize) -> bool {
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return false;
    }
    let count = trimmed.chars().take_while(|&c| c == fence_char).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_atx_heading(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = trimmed[hashes..].strip_prefix(' ')?;
    Some((hashes as u8, rest.trim()))
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in trimmed.chars() {
        if ch.is_whitespace() {
            continue;
        }
        match marker {
            None if matches!(ch, '-' | '*' | '_') => {
                marker = Some(ch);
                count = 1;
            }
            Some(m) if ch == m => count += 1,
            _ => return false,
        }
    }
    count >= 3
}

fn parse_quote_or_callout(
    buffer: &TextBuffer,
    start: usize,
    total: usize,
) -> (DocumentBlock, usize) {
    let first = strip_quote_prefix(buffer.line_str(start).unwrap_or(""));
    if let Some((callout_type, title)) = parse_callout_header(first) {
        let mut idx = start + 1;
        let mut lines = Vec::new();
        while idx < total {
            let raw = buffer.line_str(idx).unwrap_or("").trim();
            if !raw.starts_with('>') {
                break;
            }
            lines.push(parse_inlines(strip_quote_prefix(raw)));
            idx += 1;
        }
        return (
            DocumentBlock {
                line_range: start..idx,
                kind: BlockKind::Callout {
                    callout_type: sanitize_identifier_text(callout_type),
                    title: sanitize_prose_text(title),
                    lines,
                },
            },
            idx,
        );
    }

    let mut idx = start + 1;
    let mut parts = vec![first.trim_end()];
    while idx < total {
        let raw = buffer.line_str(idx).unwrap_or("").trim();
        if !raw.starts_with('>') {
            break;
        }
        let body = strip_quote_prefix(raw);
        if parse_callout_header(body).is_some() {
            break;
        }
        parts.push(body.trim_end());
        idx += 1;
    }

    (
        DocumentBlock {
            line_range: start..idx,
            kind: BlockKind::Blockquote {
                spans: parse_inlines(&parts.join(" ")),
            },
        },
        idx,
    )
}

fn strip_quote_prefix(line: &str) -> &str {
    let after = line.trim_start().strip_prefix('>').unwrap_or(line);
    after.strip_prefix(' ').unwrap_or(after)
}

fn parse_callout_header(line: &str) -> Option<(&str, &str)> {
    let rest = line.trim_start().strip_prefix("[!")?;
    let end = rest.find(']')?;
    let kind = rest[..end].trim();
    if kind.is_empty() {
        return None;
    }
    // `[!faq]-` and `[!faq]+` set the fold state, not the title.
    let after = &rest[end + 1..];
    let title = after.strip_prefix(['-', '+']).unwrap_or(after).trim();
    Some((kind, if title.is_empty() { kind } else { title }))
}

fn leading_indent_level(raw: &str) -> (u8, &str) {
    let mut cols = 0usize;
    let mut byte_idx = 0usize;
    for ch in raw.chars() {
        match ch {
            ' ' => {
                cols += 1;
                byte_idx += 1;
            }
            '\t' => {
                cols += 2;
                byte_idx += 1;
            }
            _ => break,
        }
    }
    ((cols / 2).min(16) as u8, &raw[byte_idx..])
}

fn strip_bullet(trimmed: &str) -> Option<&str> {
    trimmed.strip_prefix(['-', '*', '+'])?.strip_prefix(' ')
}

fn parse_task_item(raw: &str) -> Option<(bool, u8, &str)> {
    let (indent, trimmed) = leading_indent_level(raw);
    let rest = strip_bullet(trimmed)?;
    if let Some(body) = rest.strip_prefix("[ ] ") {
        return Some((false, indent, body));
    }
    if let Some(body) = rest
        .strip_prefix("[x] ")
        .or_else(|| rest.strip_prefix("[X] "))
    {
        return Some((true, indent, body));
    }
    None
}

fn parse_list_item(raw: &str) -> Option<(bool, Option<u32>, u8, &str)> {
    let (indent, trimmed) = leading_indent_level(raw);
    if let Some(body) = strip_bullet(trimmed) {
        return Some((false, None, indent, body));
    }
    let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 {
        let after = &trimmed[digits..];
        if let Some(body) = after
            .strip_prefix(". ")
            .or_else(|| after.strip_prefix(") "))
        {
            let num = trimmed[..digits].parse::<u32>().ok();
            return Some((true, num, indent, body));
        }
    }
    None
}
