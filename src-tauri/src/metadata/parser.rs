use crate::parse::extract as extract_meta;
use crate::parse::extract_frontmatter;
use crate::parse::scanner::{scan, Span};

use super::rich_parser::extract_rich;
use super::{FileMetadata, LinkRef};

/// Parse a single file's content into [`FileMetadata`].
///
/// Tags come from [`extract`](crate::parse::extract); links (with 1-based line
/// numbers) come from the same shared [`scanner`](crate::parse::scanner), so
/// the two views of a document's links can't drift apart.
pub fn parse_one(content: &str) -> FileMetadata {
    let doc = extract_meta(content);
    let frontmatter = extract_frontmatter(content);

    let body = crate::parse::skip_frontmatter(content);
    let fm_len = content.len() - body.len();
    let fm_lines = content[..fm_len].bytes().filter(|&b| b == b'\n').count();

    let mut links = Vec::new();
    scan(body, |span| {
        if let Span::Link(link) = span {
            let (target, display) = match link.inner.find('|') {
                Some(pipe) => (link.inner[..pipe].trim(), link.inner[pipe + 1..].trim()),
                None => (link.inner.trim(), link.inner.trim()),
            };
            if !target.is_empty() {
                links.push(LinkRef {
                    link: target.to_owned(),
                    display: display.to_owned(),
                    line: link.line + fm_lines,
                });
            }
        }
    });

    let rich = extract_rich(content);
    FileMetadata {
        links,
        tags: doc.tags,
        frontmatter,
        headings: rich.headings,
        rich_links: rich.rich_links,
        embeds: rich.embeds,
        rich_tags: rich.rich_tags,
        sections: rich.sections,
        list_items: rich.list_items,
        blocks: rich.blocks,
        frontmatter_raw: rich.frontmatter_raw,
        frontmatter_position: rich.frontmatter_position,
    }
}

/// Lowercase hex encode of a byte slice (avoid pulling in the `hex` crate).
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn push_canvas_path_link(links: &mut Vec<LinkRef>, node: &serde_json::Value, key: &str) {
    if let Some(p) = node.get(key).and_then(|v| v.as_str()) {
        let p = p.trim();
        if !p.is_empty() {
            links.push(LinkRef {
                link: p.to_owned(),
                display: p.to_owned(),
                line: 0,
            });
        }
    }
}

/// Links authored on a `.canvas` (JSONCanvas): `file` nodes link to their
/// path, `group` nodes link their `background` image path, and `text` nodes
/// are scanned for `[[wikilinks]]`/tags like a note.
/// Malformed JSON yields empty metadata rather than an error.
pub fn parse_canvas(content: &str) -> FileMetadata {
    let mut meta = FileMetadata::default();
    let Ok(doc) = serde_json::from_str::<serde_json::Value>(content) else {
        return meta;
    };
    let Some(nodes) = doc.get("nodes").and_then(|n| n.as_array()) else {
        return meta;
    };
    for node in nodes {
        match node.get("type").and_then(|t| t.as_str()) {
            Some("file") => push_canvas_path_link(&mut meta.links, node, "file"),
            Some("group") => push_canvas_path_link(&mut meta.links, node, "background"),
            Some("text") => {
                if let Some(t) = node.get("text").and_then(|t| t.as_str()) {
                    let sub = parse_one(t);
                    meta.links.extend(sub.links.into_iter().map(|mut l| {
                        l.line = 0;
                        l
                    }));
                    meta.tags.extend(sub.tags);
                }
            }
            _ => {}
        }
    }
    meta
}
