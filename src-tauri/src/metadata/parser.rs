use crate::parse::extract as extract_meta;
use crate::search::extract_frontmatter;

use super::{FileMetadata, LinkRef};

/// Parse a single file's content into [`FileMetadata`].
pub fn parse_one(content: &str) -> FileMetadata {
    let doc = extract_meta(content);
    let frontmatter = extract_frontmatter(content);

    // Build link refs with line numbers by re-scanning line-by-line for `[[`.
    let mut links = Vec::new();
    let mut in_inline_code = false;
    let mut in_fenced = false;
    for (idx, line) in content.lines().enumerate() {
        let bytes = line.as_bytes();
        let mut j = 0;
        while j < bytes.len() {
            // Fenced toggle.
            if !in_inline_code
                && j + 2 < bytes.len()
                && ((bytes[j] == b'`' && bytes[j + 1] == b'`' && bytes[j + 2] == b'`')
                    || (bytes[j] == b'~' && bytes[j + 1] == b'~' && bytes[j + 2] == b'~'))
            {
                in_fenced = !in_fenced;
                j += 3;
                continue;
            }
            if in_fenced {
                j += 1;
                continue;
            }
            if bytes[j] == b'`' {
                in_inline_code = !in_inline_code;
                j += 1;
                continue;
            }
            if in_inline_code {
                j += 1;
                continue;
            }
            if j + 1 < bytes.len() && bytes[j] == b'[' && bytes[j + 1] == b'[' {
                let start = j + 2;
                if let Some(rel) = line[start..].find("]]") {
                    let inner = &line[start..start + rel];
                    let (target, alias) = if let Some(pipe) = inner.find('|') {
                        (&inner[..pipe], &inner[pipe + 1..])
                    } else {
                        (inner, inner)
                    };
                    let target = target.trim();
                    if !target.is_empty() {
                        links.push(LinkRef {
                            link: target.to_owned(),
                            display: alias.trim().to_owned(),
                            line: idx + 1,
                        });
                    }
                    j = start + rel + 2;
                    continue;
                }
            }
            j += 1;
        }
        // Reset inline-code at each line boundary (a stray backtick can't span lines).
        in_inline_code = false;
    }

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
