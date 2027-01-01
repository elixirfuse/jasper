//! Rich Obsidian-parity metadata extraction (headings, sections, list items,
//! block IDs, UTF-16 byte/line/col positions, and raw YAML frontmatter).

use std::cell::Cell;
use std::collections::HashMap;

use crate::parse::md_links::local_links;
use crate::parse::scanner::{scan, split_alias, Span};

use super::cache::types::{
    BlockCache, HeadingCache, ListItemCache, PosLoc, PosSpan, RichLinkCache, SectionCache, TagCache,
};

pub(crate) struct RichMetadata {
    pub headings: Vec<HeadingCache>,
    pub rich_links: Vec<RichLinkCache>,
    pub embeds: Vec<RichLinkCache>,
    pub rich_tags: Vec<TagCache>,
    pub sections: Vec<SectionCache>,
    pub list_items: Vec<ListItemCache>,
    pub blocks: HashMap<String, BlockCache>,
    pub frontmatter_raw: Option<String>,
    pub frontmatter_position: Option<PosSpan>,
}

struct LineEntry {
    byte_start: usize,
    byte_end_no_nl: usize,
    utf16_start: usize,
}

struct LineIndex<'a> {
    src: &'a str,
    lines: Vec<LineEntry>,
    /// Last `(line, byte, col)` resolved. Offsets arrive mostly in source
    /// order, so the next column is counted from here instead of from the
    /// line start: re-encoding the whole prefix per tag made one long line
    /// of `#a #a ...` quadratic (300 KB took minutes, under the cache lock).
    cursor: Cell<(usize, usize, usize)>,
}

impl<'a> LineIndex<'a> {
    fn new(src: &'a str) -> Self {
        let mut lines = Vec::new();
        let bytes = src.as_bytes();
        let mut byte_start = 0usize;
        let mut utf16_acc = 0usize;
        let mut i = 0usize;
        while i <= bytes.len() {
            if i == bytes.len() || bytes[i] == b'\n' {
                let mut byte_end_no_nl = i;
                if byte_end_no_nl > byte_start && bytes[byte_end_no_nl - 1] == b'\r' {
                    byte_end_no_nl -= 1;
                }
                let line_str = &src[byte_start..i];
                let u16_len = line_str.encode_utf16().count();
                lines.push(LineEntry {
                    byte_start,
                    byte_end_no_nl,
                    utf16_start: utf16_acc,
                });
                if i == bytes.len() {
                    break;
                }
                utf16_acc += u16_len + 1; // +1 for '\n'
                byte_start = i + 1;
            }
            i += 1;
        }
        Self {
            src,
            lines,
            cursor: Cell::new((0, 0, 0)),
        }
    }

    fn loc_at(&self, byte_off: usize) -> PosLoc {
        let clamped = byte_off.min(self.src.len());
        let idx = match self.lines.binary_search_by_key(&clamped, |l| l.byte_start) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let entry = &self.lines[idx];
        let end = clamped.max(entry.byte_start);
        let col = if end <= self.src.len() && self.src.is_char_boundary(end) {
            let (c_line, c_byte, c_col) = self.cursor.get();
            let (from, base) = if c_line == idx && c_byte <= end {
                (c_byte, c_col)
            } else {
                (entry.byte_start, 0)
            };
            let col = base + self.src[from..end].encode_utf16().count();
            self.cursor.set((idx, end, col));
            col
        } else {
            0
        };
        PosLoc {
            line: idx,
            col,
            offset: entry.utf16_start + col,
        }
    }

    fn span(&self, start_byte: usize, end_byte: usize) -> PosSpan {
        PosSpan {
            start: self.loc_at(start_byte),
            end: self.loc_at(end_byte),
        }
    }

    fn line_text(&self, idx: usize) -> &'a str {
        let l = &self.lines[idx];
        &self.src[l.byte_start..l.byte_end_no_nl]
    }
}

fn parse_frontmatter_span(idx: &LineIndex<'_>) -> Option<(String, PosSpan, usize)> {
    if idx.lines.is_empty() {
        return None;
    }
    if crate::parse::strip_bom(idx.line_text(0)).trim_end() != "---" {
        return None;
    }
    for i in 1..idx.lines.len() {
        let t = idx.line_text(i).trim_end();
        if t == "---" || t == "..." {
            let raw = if i > 1 {
                let s = idx.lines[1].byte_start;
                let e = idx.lines[i - 1].byte_end_no_nl;
                idx.src[s..e].to_string()
            } else {
                String::new()
            };
            let span = idx.span(idx.lines[0].byte_start, idx.lines[i].byte_end_no_nl);
            return Some((raw, span, i + 1));
        }
    }
    None
}

pub(crate) fn fence_opener(trimmed_start: &str) -> Option<(u8, usize)> {
    let b = trimmed_start.as_bytes();
    let ch = *b.first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = b.iter().take_while(|&&c| c == ch).count();
    if len < 3 {
        return None;
    }
    if ch == b'`' && trimmed_start[len..].contains('`') {
        return None;
    }
    Some((ch, len))
}

pub(crate) fn is_fence_closer(trimmed_start: &str, ch: u8, min_len: usize) -> bool {
    let b = trimmed_start.as_bytes();
    let len = b.iter().take_while(|&&c| c == ch).count();
    len >= min_len && trimmed_start[len..].trim().is_empty()
}

fn parse_atx_heading(trimmed_start: &str) -> Option<(u8, String)> {
    let level = trimmed_start.bytes().take_while(|&b| b == b'#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let rest = &trimmed_start[level..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = rest.trim();
    // Strip optional trailing ATX closing hashes (`## Title ##`).
    if let Some(stripped) = text.strip_suffix(|c: char| c == '#') {
        let candidate = stripped.trim_end_matches('#');
        if candidate.is_empty() || candidate.ends_with([' ', '\t']) {
            text = candidate.trim_end();
        }
    }
    // Strip trailing `^block-id` if present.
    if let Some((before, id)) = split_block_id(text) {
        let _ = id;
        text = before.trim_end();
    }
    Some((level as u8, text.to_string()))
}

fn split_block_id(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim_end();
    let caret = trimmed.rfind('^')?;
    if caret > 0 && !trimmed[..caret].ends_with([' ', '\t']) {
        return None;
    }
    let id = &trimmed[caret + 1..];
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    Some((trimmed[..caret].trim_end(), id))
}

fn list_marker(line: &str) -> Option<(usize, Option<String>)> {
    let indent = line
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    let rest = &line[indent..];
    let after_marker = if let Some(r) = rest
        .strip_prefix("- ")
        .or_else(|| rest.strip_prefix("* "))
        .or_else(|| rest.strip_prefix("+ "))
    {
        r
    } else {
        let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits == 0 || digits > 9 {
            return None;
        }
        let after_num = &rest[digits..];
        after_num
            .strip_prefix(". ")
            .or_else(|| after_num.strip_prefix(") "))?
    };
    let task = if let Some(b) = after_marker.strip_prefix('[') {
        let mut chars = b.chars();
        match (chars.next(), chars.next(), chars.next()) {
            (Some(c), Some(']'), Some(' ') | Some('\t') | None) => Some(c.to_string()),
            _ => None,
        }
    } else {
        None
    };
    Some((indent, task))
}

fn is_thematic_break(trimmed: &str) -> bool {
    let mut ch = None;
    let mut count = 0usize;
    for b in trimmed.bytes() {
        if b == b' ' || b == b'\t' {
            continue;
        }
        if !matches!(b, b'-' | b'*' | b'_') {
            return false;
        }
        if let Some(prev) = ch {
            if prev != b {
                return false;
            }
        } else {
            ch = Some(b);
        }
        count += 1;
    }
    count >= 3
}

pub(crate) fn extract_rich(content: &str) -> RichMetadata {
    let idx = LineIndex::new(content);
    let mut headings = Vec::new();
    let mut sections = Vec::new();
    let mut list_items = Vec::new();
    let mut blocks = HashMap::new();
    let mut frontmatter_raw = None;
    let mut frontmatter_position = None;

    let mut line_i = 0usize;
    if let Some((raw, pos, next_i)) = parse_frontmatter_span(&idx) {
        frontmatter_raw = Some(raw);
        frontmatter_position = Some(pos);
        sections.push(SectionCache {
            kind: "yaml".to_string(),
            position: pos,
            id: None,
        });
        line_i = next_i;
    }

    let body_byte_start = idx
        .lines
        .get(line_i)
        .map_or(content.len(), |l| l.byte_start);
    let body = &content[body_byte_start..];

    // Links, embeds, and tags via the shared code-skip scanner so positions and
    // code-skipping agree 1:1 with `extract` / `parse_one`.
    let mut rich_links = Vec::new();
    let mut embeds = Vec::new();
    let mut rich_tags = Vec::new();
    scan(body, |span| match span {
        Span::Link(link) => {
            let (target, alias) = split_alias(link.inner);
            let (target, display) = (target.trim(), alias.unwrap_or(target).trim());
            if target.is_empty() {
                return;
            }
            let abs_start = body_byte_start + link.range.start;
            let abs_end = body_byte_start + link.range.end;
            let item = RichLinkCache {
                link: target.to_owned(),
                original: content[abs_start..abs_end].to_owned(),
                display_text: display.to_owned(),
                position: idx.span(abs_start, abs_end),
            };
            if link.is_embed {
                embeds.push(item);
            } else {
                rich_links.push(item);
            }
        }
        Span::Tag { name, range } => {
            let abs_start = body_byte_start + range.start;
            let abs_end = body_byte_start + range.end;
            rich_tags.push(TagCache {
                tag: format!("#{name}"),
                position: idx.span(abs_start, abs_end),
            });
        }
        Span::Text(_) => {}
    });
    let md_links = local_links(body);
    // `LineIndex` is only linear when asked in text order, and an image inside
    // a link starts before the link ends.
    let mut offsets: Vec<usize> = md_links
        .iter()
        .flat_map(|l| [l.link.range.start, l.link.range.end])
        .map(|at| body_byte_start + at)
        .collect();
    offsets.sort_unstable();
    let locs: HashMap<usize, PosLoc> = offsets.iter().map(|&at| (at, idx.loc_at(at))).collect();
    for l in md_links {
        let range = body_byte_start + l.link.range.start..body_byte_start + l.link.range.end;
        let item = RichLinkCache {
            link: l.target(),
            original: content[range.clone()].to_owned(),
            display_text: body[l.link.text.clone()].trim().to_owned(),
            position: PosSpan {
                start: locs[&range.start],
                end: locs[&range.end],
            },
        };
        if l.link.is_image {
            embeds.push(item);
        } else {
            rich_links.push(item);
        }
    }
    for list in [&mut rich_links, &mut embeds] {
        list.sort_by_key(|l| l.position.start.offset);
    }

    // Block pass: headings, sections, list items, and `^block-id` blocks.
    let mut cur_kind: Option<&'static str> = None;
    let mut cur_start_line = 0usize;
    let mut cur_end_line = 0usize;
    let mut cur_id: Option<String> = None;
    let mut list_stack: Vec<(usize, usize)> = Vec::new(); // (indent, line_idx)
    let mut list_section_start = 0usize;

    let flush_section = |kind_opt: &mut Option<&'static str>,
                         start_l: usize,
                         end_l: usize,
                         id_opt: &mut Option<String>,
                         out: &mut Vec<SectionCache>| {
        if let Some(kind) = kind_opt.take() {
            let span = idx.span(
                idx.lines[start_l].byte_start,
                idx.lines[end_l].byte_end_no_nl,
            );
            out.push(SectionCache {
                kind: kind.to_string(),
                position: span,
                id: id_opt.take(),
            });
        } else {
            *id_opt = None;
        }
    };

    while line_i < idx.lines.len() {
        let text = idx.line_text(line_i);
        let trimmed_start = text.trim_start_matches([' ', '\t']);
        let leading = text.len() - trimmed_start.len();

        if trimmed_start.is_empty() {
            flush_section(
                &mut cur_kind,
                cur_start_line,
                cur_end_line,
                &mut cur_id,
                &mut sections,
            );
            list_stack.clear();
            line_i += 1;
            continue;
        }

        // Fenced code block.
        if leading <= 3 {
            if let Some((fch, flen)) = fence_opener(trimmed_start) {
                flush_section(
                    &mut cur_kind,
                    cur_start_line,
                    cur_end_line,
                    &mut cur_id,
                    &mut sections,
                );
                list_stack.clear();
                let start_l = line_i;
                let mut end_l = line_i;
                line_i += 1;
                while line_i < idx.lines.len() {
                    end_l = line_i;
                    let t = idx.line_text(line_i).trim_start_matches([' ', '\t']);
                    if is_fence_closer(t, fch, flen) {
                        line_i += 1;
                        break;
                    }
                    line_i += 1;
                }
                sections.push(SectionCache {
                    kind: "code".to_string(),
                    position: idx.span(
                        idx.lines[start_l].byte_start,
                        idx.lines[end_l].byte_end_no_nl,
                    ),
                    id: None,
                });
                continue;
            }
        }

        if let Some((_, bid)) = split_block_id(text) {
            let span = idx.span(
                idx.lines[line_i].byte_start,
                idx.lines[line_i].byte_end_no_nl,
            );
            blocks.insert(
                bid.to_string(),
                BlockCache {
                    id: bid.to_string(),
                    position: span,
                },
            );
            cur_id = Some(bid.to_string());
        }

        // ATX Heading.
        if leading <= 3 {
            if let Some((level, heading)) = parse_atx_heading(trimmed_start) {
                flush_section(
                    &mut cur_kind,
                    cur_start_line,
                    cur_end_line,
                    &mut cur_id,
                    &mut sections,
                );
                list_stack.clear();
                let span = idx.span(
                    idx.lines[line_i].byte_start,
                    idx.lines[line_i].byte_end_no_nl,
                );
                headings.push(HeadingCache {
                    heading,
                    level,
                    position: span,
                });
                let hid = split_block_id(text).map(|(_, id)| id.to_string());
                sections.push(SectionCache {
                    kind: "heading".to_string(),
                    position: span,
                    id: hid,
                });
                line_i += 1;
                continue;
            }
        }

        // Thematic break.
        if leading <= 3 && is_thematic_break(trimmed_start) && cur_kind != Some("list") {
            flush_section(
                &mut cur_kind,
                cur_start_line,
                cur_end_line,
                &mut cur_id,
                &mut sections,
            );
            sections.push(SectionCache {
                kind: "thematicBreak".to_string(),
                position: idx.span(
                    idx.lines[line_i].byte_start,
                    idx.lines[line_i].byte_end_no_nl,
                ),
                id: None,
            });
            line_i += 1;
            continue;
        }

        // List item.
        if let Some((indent, task)) = list_marker(text) {
            if cur_kind != Some("list") {
                flush_section(
                    &mut cur_kind,
                    cur_start_line,
                    cur_end_line,
                    &mut cur_id,
                    &mut sections,
                );
                cur_kind = Some("list");
                cur_start_line = line_i;
                list_section_start = line_i;
                list_stack.clear();
            }
            cur_end_line = line_i;
            while let Some(&(top_indent, _)) = list_stack.last() {
                if indent <= top_indent {
                    list_stack.pop();
                } else {
                    break;
                }
            }
            let parent = list_stack
                .last()
                .map(|&(_, pline)| pline as isize)
                .unwrap_or(-(list_section_start as isize));
            list_stack.push((indent, line_i));
            list_items.push(ListItemCache {
                position: idx.span(
                    idx.lines[line_i].byte_start,
                    idx.lines[line_i].byte_end_no_nl,
                ),
                parent,
                task,
            });
            line_i += 1;
            continue;
        }

        // Blockquote / callout.
        if leading <= 3 && trimmed_start.starts_with('>') {
            let is_callout = trimmed_start[1..].trim_start().starts_with("[!");
            let next_kind = if cur_kind == Some("callout") || is_callout {
                "callout"
            } else {
                "blockquote"
            };
            if cur_kind != Some(next_kind) {
                flush_section(
                    &mut cur_kind,
                    cur_start_line,
                    cur_end_line,
                    &mut cur_id,
                    &mut sections,
                );
                cur_kind = Some(next_kind);
                cur_start_line = line_i;
                list_stack.clear();
            }
            cur_end_line = line_i;
            line_i += 1;
            continue;
        }

        // Table row.
        if trimmed_start.starts_with('|') {
            if cur_kind != Some("table") {
                flush_section(
                    &mut cur_kind,
                    cur_start_line,
                    cur_end_line,
                    &mut cur_id,
                    &mut sections,
                );
                cur_kind = Some("table");
                cur_start_line = line_i;
                list_stack.clear();
            }
            cur_end_line = line_i;
            line_i += 1;
            continue;
        }

        // Continuation of an open list or blockquote, or a paragraph.
        if cur_kind.is_none() {
            cur_kind = Some("paragraph");
            cur_start_line = line_i;
        }
        cur_end_line = line_i;
        line_i += 1;
    }

    flush_section(
        &mut cur_kind,
        cur_start_line,
        cur_end_line,
        &mut cur_id,
        &mut sections,
    );

    RichMetadata {
        headings,
        rich_links,
        embeds,
        rich_tags,
        sections,
        list_items,
        blocks,
        frontmatter_raw,
        frontmatter_position,
    }
}

#[cfg(test)]
mod tests {
    use super::extract_rich;

    #[test]
    fn extracts_frontmatter_headings_links_embeds_tags_sections_lists_and_blocks() {
        let md = "---\ntitle: Hello\ntags: [one, two]\n---\n\n# Top Heading\n\nPara with [[Target|Alias]] and ![[Img.png]] and #body-tag ^blk1\n\n- [x] task one\n  - nested\n\n```js\n# Not a heading\n[[NotALink]] #not-a-tag\n```\n";
        let r = extract_rich(md);
        assert_eq!(
            r.frontmatter_raw.as_deref(),
            Some("title: Hello\ntags: [one, two]")
        );
        let fm_pos = r.frontmatter_position.expect("frontmatter position");
        assert_eq!(fm_pos.start.line, 0);
        assert_eq!(fm_pos.end.line, 3);

        assert_eq!(r.headings.len(), 1);
        assert_eq!(r.headings[0].heading, "Top Heading");
        assert_eq!(r.headings[0].level, 1);
        assert_eq!(r.headings[0].position.start.line, 5);

        assert_eq!(r.rich_links.len(), 1);
        assert_eq!(r.rich_links[0].link, "Target");
        assert_eq!(r.rich_links[0].display_text, "Alias");
        assert_eq!(r.rich_links[0].original, "[[Target|Alias]]");

        assert_eq!(r.embeds.len(), 1);
        assert_eq!(r.embeds[0].link, "Img.png");
        assert_eq!(r.embeds[0].original, "![[Img.png]]");

        assert_eq!(r.rich_tags.len(), 1);
        assert_eq!(r.rich_tags[0].tag, "#body-tag");

        assert!(r.blocks.contains_key("blk1"));
        assert_eq!(r.list_items.len(), 2);
        assert_eq!(r.list_items[0].task.as_deref(), Some("x"));
        assert_eq!(
            r.list_items[1].parent,
            r.list_items[0].position.start.line as isize
        );

        let kinds: Vec<&str> = r.sections.iter().map(|s| s.kind.as_str()).collect();
        assert_eq!(kinds, vec!["yaml", "heading", "paragraph", "list", "code"]);
    }

    #[test]
    fn utf16_offsets_handle_multibyte_chars() {
        // '😀' is 4 bytes UTF-8, 2 code units UTF-16.
        let md = "😀 [[Note]]";
        let r = extract_rich(md);
        assert_eq!(r.rich_links.len(), 1);
        assert_eq!(r.rich_links[0].position.start.col, 3);
        assert_eq!(r.rich_links[0].position.start.offset, 3);
    }

    #[test]
    fn utf16_offsets_of_many_tags_on_one_line_match_a_direct_count() {
        let md = "é😀 #t1 x [[A]] 漢字 #t2 😀😀 #t3\nnext #t4 é [[B]]";
        let r = extract_rich(md);
        let want = |byte: usize| md[..byte].encode_utf16().count();
        let tag_bytes: Vec<usize> = md.match_indices("#t").map(|(i, _)| i).collect();
        assert_eq!(r.rich_tags.len(), tag_bytes.len());
        for (tag, byte) in r.rich_tags.iter().zip(tag_bytes) {
            assert_eq!(tag.position.start.offset, want(byte));
            assert_eq!(tag.position.end.offset, want(byte + 3));
        }
        let link_bytes: Vec<usize> = md.match_indices("[[").map(|(i, _)| i).collect();
        for (link, byte) in r.rich_links.iter().zip(link_bytes) {
            assert_eq!(link.position.start.offset, want(byte));
            assert_eq!(link.position.end.offset, want(byte + 5));
        }
    }

    /// Positions were computed by re-encoding the line prefix for every tag
    /// or link: quadratic on one long line, run under the metadata cache
    /// write lock. 300 KB of `#a ` took tens of seconds; a 3 MB note, hours.
    #[test]
    fn one_long_line_of_tags_indexes_in_linear_time() {
        let md = "#a ".repeat(100_000);
        let started = std::time::Instant::now();
        let r = extract_rich(&md);
        assert_eq!(r.rich_tags.len(), 100_000);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(3),
            "took {:?}",
            started.elapsed()
        );
    }
}
