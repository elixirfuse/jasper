//! Linear line-by-line block parser for Live Preview.

use std::ops::Range;

use super::{
    ListMarkerKind, LpBlock, QuoteLine, Span16, TableAlign, TableCell, Utf16Mapper, MAX_DOC_LINES,
};

pub(super) struct BlockParseOutput {
    pub(super) frontmatter: Option<Span16>,
    pub(super) blocks: Vec<LpBlock>,
    /// Sorted, non-overlapping UTF-8 byte ranges excluded from inline parsing
    /// (frontmatter, fenced code blocks, display math blocks).
    pub(super) excluded_bytes: Vec<Range<usize>>,
}

struct Line<'a> {
    start: usize,
    end: usize,     // excludes trailing \n / \r\n
    raw_end: usize, // includes trailing \n / \r\n
    text: &'a str,
}

fn split_lines(src: &str) -> Vec<Line<'_>> {
    let bytes = src.as_bytes();
    let mut lines = Vec::new();
    let mut pos = 0usize;
    while pos < bytes.len() && lines.len() < MAX_DOC_LINES {
        let line_start = pos;
        while pos < bytes.len() && bytes[pos] != b'\n' {
            pos += 1;
        }
        let mut line_end = pos;
        if line_end > line_start && bytes[line_end - 1] == b'\r' {
            line_end -= 1;
        }
        if pos < bytes.len() && bytes[pos] == b'\n' {
            pos += 1;
        }
        lines.push(Line {
            start: line_start,
            end: line_end,
            raw_end: pos,
            text: &src[line_start..line_end],
        });
    }
    lines
}

fn parse_fence_open(line: &str) -> Option<(u8, usize, String)> {
    let trimmed = line.trim_start_matches(' ');
    let leading_spaces = line.len() - trimmed.len();
    if leading_spaces > 3 {
        return None;
    }
    let first = trimmed.as_bytes().first().copied()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == first).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    if first == b'`' && info.contains('`') {
        return None;
    }
    let lang = info.split_whitespace().next().unwrap_or("").to_string();
    Some((first, count, lang))
}

fn is_fence_close(line: &str, ch: u8, min_len: usize) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let count = trimmed.bytes().take_while(|&b| b == ch).count();
    count >= min_len && trimmed[count..].trim().is_empty()
}

fn parse_heading(line: &str) -> Option<(u8, usize)> {
    let b = line.as_bytes();
    let mut hashes = 0usize;
    while hashes < b.len() && hashes < 6 && b[hashes] == b'#' {
        hashes += 1;
    }
    if hashes == 0 || hashes >= b.len() {
        return None;
    }
    if b[hashes] != b' ' && b[hashes] != b'\t' {
        return None;
    }
    let mut marker_end = hashes + 1;
    while marker_end < b.len() && (b[marker_end] == b' ' || b[marker_end] == b'\t') {
        marker_end += 1;
    }
    Some((hashes as u8, marker_end))
}

fn is_hr(line: &str) -> bool {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return false;
    }
    let mut marker: Option<u8> = None;
    let mut count = 0usize;
    for b in trimmed.bytes() {
        if b == b' ' || b == b'\t' {
            continue;
        }
        if b == b'-' || b == b'*' || b == b'_' {
            if let Some(m) = marker {
                if m != b {
                    return false;
                }
            } else {
                marker = Some(b);
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn quote_prefix_info(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut depth = 0u8;
    let mut last_end = 0usize;
    loop {
        let mut spaces = 0usize;
        while i + spaces < bytes.len() && bytes[i + spaces] == b' ' && spaces < 3 {
            spaces += 1;
        }
        if i + spaces < bytes.len() && bytes[i + spaces] == b'>' {
            depth = depth.saturating_add(1);
            i += spaces + 1;
            if i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            last_end = i;
        } else {
            break;
        }
    }
    (depth > 0).then_some((depth, last_end))
}

fn parse_callout_head(after_quote: &str) -> Option<(String, Option<char>, String, usize)> {
    let rest = after_quote.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let kind = &rest[..close];
    if kind.is_empty()
        || kind.len() > 64
        || !kind
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let mut idx = 2 + close + 1;
    let fold = match after_quote[idx..].chars().next() {
        Some(c @ ('+' | '-')) => {
            idx += 1;
            Some(c)
        }
        _ => None,
    };
    if idx < after_quote.len() && !after_quote[idx..].starts_with([' ', '\t']) {
        return None;
    }
    let title_part = after_quote[idx..].trim();
    let title = if title_part.is_empty() {
        let lower = kind.to_ascii_lowercase();
        let mut c = lower.chars();
        match c.next() {
            Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
            None => String::new(),
        }
    } else {
        title_part.to_string()
    };
    Some((kind.to_ascii_lowercase(), fold, title, idx))
}

fn parse_table_delim(line: &str) -> Option<Vec<TableAlign>> {
    if !line.contains('|') && !line.contains('-') {
        return None;
    }
    let cells = split_table_row(line, 0);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for (_, _, raw) in cells {
        let t = raw.trim();
        if t.is_empty() {
            return None;
        }
        let left = t.starts_with(':');
        let right = t.ends_with(':');
        let inner = t
            .strip_prefix(':')
            .unwrap_or(t)
            .strip_suffix(':')
            .unwrap_or(t.strip_prefix(':').unwrap_or(t));
        if inner.is_empty() || !inner.bytes().all(|b| b == b'-') {
            return None;
        }
        aligns.push(match (left, right) {
            (true, true) => TableAlign::Center,
            (true, false) => TableAlign::Left,
            (false, true) => TableAlign::Right,
            (false, false) => TableAlign::None,
        });
    }
    Some(aligns)
}

/// Split a GFM table row into `(byte_from, byte_to, trimmed_text)` cells.
fn split_table_row(line: &str, line_byte_start: usize) -> Vec<(usize, usize, String)> {
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut end = bytes.len();
    while start < end && (bytes[start] == b' ' || bytes[start] == b'\t') {
        start += 1;
    }
    while end > start && (bytes[end - 1] == b' ' || bytes[end - 1] == b'\t') {
        end -= 1;
    }
    if start < end && bytes[start] == b'|' {
        start += 1;
    }
    if end > start && bytes[end - 1] == b'|' && (end < 2 || bytes[end - 2] != b'\\') {
        end -= 1;
    }
    let mut cells = Vec::new();
    let mut cell_start = start;
    let mut i = start;
    let mut in_code = false;
    while i <= end {
        let at_sep = if i == end {
            true
        } else if bytes[i] == b'\\' && i + 1 < end {
            i += 2;
            continue;
        } else if bytes[i] == b'`' {
            in_code = !in_code;
            i += 1;
            continue;
        } else {
            !in_code && bytes[i] == b'|'
        };
        if at_sep {
            let slice = &line[cell_start..i];
            let trim_l = slice.len() - slice.trim_start().len();
            let trim_r = slice.len() - slice.trim_end().len();
            let from = line_byte_start + cell_start + trim_l;
            let to = line_byte_start + i - trim_r.min(i - cell_start - trim_l);
            cells.push((from, to.max(from), slice.trim().replace("\\|", "|")));
            cell_start = i + 1;
        }
        i += 1;
    }
    cells
}

fn parse_list_item(line: &Line<'_>, mapper: &Utf16Mapper) -> Option<LpBlock> {
    let s = line.text;
    let b = s.as_bytes();
    let mut indent_bytes = 0usize;
    let mut cols = 0usize;
    while indent_bytes < b.len() {
        match b[indent_bytes] {
            b' ' => {
                cols += 1;
                indent_bytes += 1;
            }
            b'\t' => {
                cols += 4 - (cols % 4);
                indent_bytes += 1;
            }
            _ => break,
        }
    }
    let rest = &s[indent_bytes..];
    let rb = rest.as_bytes();
    let (marker_len, is_bullet) = if rb.len() >= 2
        && (rb[0] == b'-' || rb[0] == b'*' || rb[0] == b'+')
        && (rb[1] == b' ' || rb[1] == b'\t')
    {
        (2usize, true)
    } else {
        let digits = rb.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0
            && digits <= 9
            && digits + 1 < rb.len()
            && (rb[digits] == b'.' || rb[digits] == b')')
            && (rb[digits + 1] == b' ' || rb[digits + 1] == b'\t')
        {
            (digits + 2, false)
        } else {
            return None;
        }
    };

    let marker_from_b = line.start + indent_bytes;
    let marker_to_b = marker_from_b + marker_len;
    let after = &rest[marker_len..];
    let marker = if is_bullet && after.len() >= 4 {
        let ab = after.as_bytes();
        if ab[0] == b'[' && ab[2] == b']' && (ab[3] == b' ' || ab[3] == b'\t') {
            if let Some(ch) = after[1..].chars().next() {
                if ch.len_utf8() == 1 {
                    ListMarkerKind::Task {
                        check_char: ch,
                        check_from: mapper.map(marker_to_b),
                        check_to: mapper.map(marker_to_b + 3),
                    }
                } else {
                    ListMarkerKind::Bullet
                }
            } else {
                ListMarkerKind::Bullet
            }
        } else {
            ListMarkerKind::Bullet
        }
    } else if is_bullet {
        ListMarkerKind::Bullet
    } else {
        ListMarkerKind::Ordered
    };

    Some(LpBlock::ListItem {
        line_from: mapper.map(line.start),
        line_to: mapper.map(line.end),
        marker_from: mapper.map(marker_from_b),
        marker_to: mapper.map(marker_to_b),
        indent: (cols / 2).min(16) as u8,
        marker,
    })
}

fn parse_footnote_def(line: &Line<'_>, mapper: &Utf16Mapper) -> Option<LpBlock> {
    let rest = line.text.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    if label.is_empty() || label.contains(char::is_whitespace) {
        return None;
    }
    Some(LpBlock::FootnoteDef {
        from: mapper.map(line.start),
        to: mapper.map(line.end),
        label: label.to_string(),
        label_from: mapper.map(line.start),
        label_to: mapper.map(line.start + 2 + close + 2),
    })
}

pub(super) fn parse_blocks(src: &str, mapper: &Utf16Mapper) -> BlockParseOutput {
    let lines = split_lines(src);
    let mut blocks = Vec::new();
    let mut excluded_bytes = Vec::new();
    let mut frontmatter = None;
    let mut i = 0usize;
    // Shortest "```" / "~~~" run found to have no closer below. No later fence
    // that long has one either, so each unclosed fence need not search again.
    let mut unclosed = [usize::MAX; 2];

    // Frontmatter on line 0 (`---` ... `---` or `...`).
    let first = lines.first().map(|l| l.text.trim_end());
    if first.is_some_and(|t| t.strip_prefix('\u{feff}').unwrap_or(t) == "---") {
        for (j, fm_line) in lines.iter().enumerate().skip(1) {
            let t = fm_line.text.trim_end();
            if t == "---" || t == "..." {
                let end_b = fm_line.end;
                frontmatter = Some(Span16 {
                    from: 0,
                    to: mapper.map(end_b),
                });
                excluded_bytes.push(0..fm_line.raw_end);
                i = j + 1;
                break;
            }
        }
    }

    while i < lines.len() {
        let line = &lines[i];
        let text = line.text;

        // 1. Fenced code block
        if let Some((f_char, f_len, lang)) = parse_fence_open(text) {
            let shortest = &mut unclosed[usize::from(f_char == b'~')];
            let mut close_idx = None;
            if f_len < *shortest {
                close_idx =
                    (i + 1..lines.len()).find(|&j| is_fence_close(lines[j].text, f_char, f_len));
                if close_idx.is_none() {
                    *shortest = f_len;
                }
            }
            if let Some(c_idx) = close_idx {
                let code_from_b = lines[i].raw_end.min(lines[c_idx].start);
                let code_to_b = if c_idx > i + 1 {
                    lines[c_idx - 1].end
                } else {
                    code_from_b
                };
                let is_mermaid = lang.eq_ignore_ascii_case("mermaid");
                blocks.push(LpBlock::CodeBlock {
                    from: mapper.map(line.start),
                    to: mapper.map(lines[c_idx].end),
                    open_line_end: mapper.map(line.end),
                    close_line_start: mapper.map(lines[c_idx].start),
                    lang,
                    code_from: mapper.map(code_from_b),
                    code_to: mapper.map(code_to_b),
                    is_mermaid,
                });
                excluded_bytes.push(line.start..lines[c_idx].raw_end);
                i = c_idx + 1;
                continue;
            }
        }

        // 2. Display math block (`$$`)
        let trimmed = text.trim();
        if trimmed.starts_with("$$") {
            if trimmed.len() > 2 && trimmed.ends_with("$$") {
                let open_pos = line.start + text.find("$$").unwrap();
                let close_pos = line.start + text.rfind("$$").unwrap();
                blocks.push(LpBlock::MathBlock {
                    from: mapper.map(line.start),
                    to: mapper.map(line.end),
                    tex_from: mapper.map(open_pos + 2),
                    tex_to: mapper.map(close_pos),
                });
                excluded_bytes.push(line.start..line.raw_end);
                i += 1;
                continue;
            } else if trimmed == "$$" {
                let mut close_idx = None;
                for (j, ml) in lines.iter().enumerate().skip(i + 1) {
                    if ml.text.trim() == "$$" {
                        close_idx = Some(j);
                        break;
                    }
                }
                if let Some(c_idx) = close_idx {
                    let tex_from_b = lines[i].raw_end.min(lines[c_idx].start);
                    let tex_to_b = if c_idx > i + 1 {
                        lines[c_idx - 1].end
                    } else {
                        tex_from_b
                    };
                    blocks.push(LpBlock::MathBlock {
                        from: mapper.map(line.start),
                        to: mapper.map(lines[c_idx].end),
                        tex_from: mapper.map(tex_from_b),
                        tex_to: mapper.map(tex_to_b),
                    });
                    excluded_bytes.push(line.start..lines[c_idx].raw_end);
                    i = c_idx + 1;
                    continue;
                }
            }
        }

        // 3. Heading
        if let Some((level, marker_end_rel)) = parse_heading(text) {
            blocks.push(LpBlock::Heading {
                from: mapper.map(line.start),
                to: mapper.map(line.end),
                marker_from: mapper.map(line.start),
                marker_to: mapper.map(line.start + marker_end_rel),
                level,
            });
            i += 1;
            continue;
        }

        // 4. Horizontal rule
        if is_hr(text) {
            blocks.push(LpBlock::HorizontalRule {
                from: mapper.map(line.start),
                to: mapper.map(line.end),
            });
            i += 1;
            continue;
        }

        // 5. Callout or Blockquote
        if let Some((first_depth, first_end_rel)) = quote_prefix_info(text) {
            let mut end_idx = i;
            let mut q_lines = vec![QuoteLine {
                line_from: mapper.map(line.start),
                line_to: mapper.map(line.end),
                marker_from: mapper.map(line.start),
                marker_to: mapper.map(line.start + first_end_rel),
                depth: first_depth,
            }];
            while end_idx + 1 < lines.len() {
                if let Some((d, end_rel)) = quote_prefix_info(lines[end_idx + 1].text) {
                    end_idx += 1;
                    let nl = &lines[end_idx];
                    q_lines.push(QuoteLine {
                        line_from: mapper.map(nl.start),
                        line_to: mapper.map(nl.end),
                        marker_from: mapper.map(nl.start),
                        marker_to: mapper.map(nl.start + end_rel),
                        depth: d,
                    });
                } else {
                    break;
                }
            }
            if let Some((callout_type, fold, title, _)) = parse_callout_head(&text[first_end_rel..])
            {
                let body_from_b = if end_idx > i {
                    lines[i + 1].start
                } else {
                    line.end
                };
                blocks.push(LpBlock::Callout {
                    from: mapper.map(line.start),
                    to: mapper.map(lines[end_idx].end),
                    callout_type,
                    fold,
                    title,
                    title_from: mapper.map(line.start + first_end_rel),
                    title_to: mapper.map(line.end),
                    body_from: mapper.map(body_from_b),
                    body_to: mapper.map(lines[end_idx].end),
                });
            } else {
                blocks.push(LpBlock::Blockquote {
                    from: mapper.map(line.start),
                    to: mapper.map(lines[end_idx].end),
                    lines: q_lines,
                });
            }
            i = end_idx + 1;
            continue;
        }

        // 6. GFM Table
        if text.contains('|') && i + 1 < lines.len() {
            if let Some(alignments) = parse_table_delim(lines[i + 1].text) {
                let raw_headers = split_table_row(text, line.start);
                if raw_headers.len() == alignments.len() && !raw_headers.is_empty() {
                    let headers = raw_headers
                        .into_iter()
                        .map(|(f, t, tx)| TableCell {
                            from: mapper.map(f),
                            to: mapper.map(t),
                            text: tx,
                        })
                        .collect();
                    let mut rows = Vec::new();
                    let mut end_idx = i + 1;
                    while end_idx + 1 < lines.len() {
                        let next_text = lines[end_idx + 1].text;
                        if next_text.trim().is_empty() || !next_text.contains('|') {
                            break;
                        }
                        end_idx += 1;
                        let nl = &lines[end_idx];
                        let mut cells: Vec<TableCell> = split_table_row(nl.text, nl.start)
                            .into_iter()
                            .take(alignments.len())
                            .map(|(f, t, tx)| TableCell {
                                from: mapper.map(f),
                                to: mapper.map(t),
                                text: tx,
                            })
                            .collect();
                        while cells.len() < alignments.len() {
                            let pos = mapper.map(nl.end);
                            cells.push(TableCell {
                                from: pos,
                                to: pos,
                                text: String::new(),
                            });
                        }
                        rows.push(cells);
                    }
                    blocks.push(LpBlock::Table {
                        from: mapper.map(line.start),
                        to: mapper.map(lines[end_idx].end),
                        alignments,
                        headers,
                        rows,
                    });
                    i = end_idx + 1;
                    continue;
                }
            }
        }

        // 7. Footnote definition
        if let Some(fn_def) = parse_footnote_def(line, mapper) {
            blocks.push(fn_def);
            i += 1;
            continue;
        }

        // 8. List / Task item
        if let Some(list_item) = parse_list_item(line, mapper) {
            blocks.push(list_item);
        }

        i += 1;
    }

    BlockParseOutput {
        frontmatter,
        blocks,
        excluded_bytes,
    }
}
