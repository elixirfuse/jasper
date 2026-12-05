use crate::parse::extract as extract_meta;
use crate::parse::extract_frontmatter;
use crate::parse::scanner::{scan, Span};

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

    FileMetadata {
        links,
        tags: doc.tags,
        frontmatter,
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
