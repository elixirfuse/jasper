//! Encoding-aware text decoding for imported files.
//!
//! Foreign exports arrive in every encoding: UTF-8 with and without BOM,
//! UTF-16 from Windows tools, legacy codepages declared inside HTML/XML.
//! [`decode_text`] sniffs the encoding the same way the reference
//! implementation does and never fails — an unknown label falls back to
//! UTF-8 with replacements.

use encoding_rs::Encoding;

/// Bytes considered when sniffing charset declarations from HTML/XML.
const DECLARATION_BYTES: usize = 1024;

enum Detected {
    /// Encoding plus the number of BOM bytes to skip.
    WithOffset(&'static Encoding, usize),
}

fn detect_encoding(head: &[u8]) -> Detected {
    // Byte-order marks win.
    if head.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Detected::WithOffset(encoding_rs::UTF_8, 3);
    }
    if head.starts_with(&[0xFF, 0xFE]) {
        return Detected::WithOffset(encoding_rs::UTF_16LE, 2);
    }
    if head.starts_with(&[0xFE, 0xFF]) {
        return Detected::WithOffset(encoding_rs::UTF_16BE, 2);
    }

    // Look for an ASCII-range charset declaration. Latin-1 decoding is
    // lossless for any byte sequence, so it exposes the declaration even
    // when the true encoding is a legacy codepage.
    let latin1 = encoding_rs::WINDOWS_1252
        .decode(&head[..head.len().min(DECLARATION_BYTES)])
        .0;
    let declaration: String = latin1.into_owned();

    for label in charset_labels(&declaration) {
        if let Some(encoding) = Encoding::for_label(label.as_bytes()) {
            return Detected::WithOffset(encoding, 0);
        }
    }

    Detected::WithOffset(encoding_rs::UTF_8, 0)
}

/// Extract candidate charset labels from an XML declaration or HTML meta
/// tags, in the order they appear.
fn charset_labels(declaration: &str) -> Vec<String> {
    let mut labels = Vec::new();

    // <?xml version="1.0" encoding="GB2312"?>
    if let Some(pos) = declaration.find("encoding") {
        let tail = &declaration[pos..];
        if let Some(label) = quoted_value(tail) {
            labels.push(label);
        }
    }

    // <meta charset="gbk"> / <meta http-equiv=... content="...; charset=...">
    let lower = declaration.to_ascii_lowercase();
    let mut search_from = 0;
    while let Some(pos) = lower[search_from..].find("charset") {
        let abs = search_from + pos;
        let tail = &declaration[abs..];
        if let Some(label) = quoted_value(tail) {
            if !labels.contains(&label) {
                labels.push(label);
            }
        }
        search_from = abs + "charset".len();
        if search_from >= declaration.len() {
            break;
        }
    }

    labels
}

/// The quoted value following the first `=` in `tail`, up to a delimiter.
fn quoted_value(tail: &str) -> Option<String> {
    let eq = tail.find('=')?;
    let rest = &tail[eq + 1..];
    let rest = rest.trim_start();
    let value = if let Some(stripped) = rest.strip_prefix('"') {
        stripped.split('"').next()?
    } else if let Some(stripped) = rest.strip_prefix('\'') {
        stripped.split('\'').next()?
    } else {
        // Unquoted: run of label characters.
        rest.split(|c: char| matches!(c, '"' | '\'' | '>' | '/' | ';' | ' ' | '\t'))
            .next()?
    };
    let label = value.trim();
    if label.is_empty() {
        None
    } else {
        Some(label.to_string())
    }
}

/// Decode bytes to a string using sniffed encoding. Unknown byte sequences
/// become U+FFFD replacement characters rather than errors.
pub fn decode_text(bytes: &[u8]) -> String {
    let Detected::WithOffset(encoding, offset) = detect_encoding(bytes);
    let (decoded, _, _) = encoding.decode(&bytes[offset.min(bytes.len())..]);
    decoded.into_owned()
}

/// Decode bytes to a string with a lossless fallback: invalid sequences map
/// to U+FFFD, matching the reference behavior of never failing a read.
pub fn decode_utf8_lossy(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf8_bom_is_stripped() {
        let bytes = [0xEF, 0xBB, 0xBF, b'h', b'i'];
        assert_eq!(decode_text(&bytes), "hi");
    }

    #[test]
    fn utf16le_bom_decodes() {
        let bytes = [0xFF, 0xFE, b'a', 0, b'b', 0];
        assert_eq!(decode_text(&bytes), "ab");
    }

    #[test]
    fn html_meta_charset() {
        let html = b"<html><head><meta charset=\"gbk\"></head><body>".to_vec();
        // "中文" encoded in GBK.
        let mut bytes = html;
        bytes.extend_from_slice(&[0xD6, 0xD0, 0xCE, 0xC4]);
        let decoded = decode_text(&bytes);
        assert_eq!(
            decoded,
            "<html><head><meta charset=\"gbk\"></head><body>中文"
        );
    }

    #[test]
    fn plain_utf8_default() {
        assert_eq!(decode_text("héllo".as_bytes()), "héllo");
    }
}
