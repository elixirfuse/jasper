//! Encoding-aware text decoding for imported files.
//!
//! Foreign exports arrive in every encoding: UTF-8 with and without BOM,
//! UTF-16 from Windows tools, legacy codepages declared inside HTML/XML.
//! [`decode_text`] sniffs the encoding the same way the reference
//! implementation does and never fails: text without a usable label is
//! UTF-8 with replacements, or Windows-1252 when it cannot be UTF-8.

use encoding_rs::Encoding;

/// Bytes considered when sniffing charset declarations from HTML/XML.
const DECLARATION_BYTES: usize = 1024;

enum Detected {
    /// Encoding plus the number of BOM bytes to skip.
    WithOffset(&'static Encoding, usize),
    /// No BOM and no usable declaration.
    Undeclared,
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

    // Text that is valid UTF-8 beyond ASCII is UTF-8, whatever it says about
    // charsets: a note about web development quotes `<meta charset=...>`.
    // (A very short legacy text can be valid UTF-8 by chance; accepted.)
    // Pure ASCII still follows its label, since ISO-2022-JP is all ASCII.
    if !head.is_ascii() && std::str::from_utf8(head).is_ok() {
        return Detected::WithOffset(encoding_rs::UTF_8, 0);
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
            // A declaration readable as ASCII proves the bytes are not
            // UTF-16 (WHATWG treats such a declaration as UTF-8), and the
            // replacement encoding (`iso-2022-kr`, `hz-gb-2312`, ...) would
            // decode the whole note to one U+FFFD. Neither is usable here.
            if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
                return Detected::WithOffset(encoding_rs::UTF_8, 0);
            }
            if encoding == encoding_rs::REPLACEMENT {
                continue;
            }
            return Detected::WithOffset(encoding, 0);
        }
    }

    Detected::Undeclared
}

/// Encoding of text that declares none: UTF-8, or Windows-1252 (Excel's
/// plain CSV, old `.txt` notes) when no byte sequence in it is multi-byte
/// UTF-8. One real sequence means a UTF-8 text with damaged bytes, which
/// keeps its replacements instead of turning into mojibake.
fn undeclared_encoding(bytes: &[u8]) -> &'static Encoding {
    if bytes.is_ascii() || bytes.utf8_chunks().any(|chunk| !chunk.valid().is_ascii()) {
        encoding_rs::UTF_8
    } else {
        encoding_rs::WINDOWS_1252
    }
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
        rest.split(['"', '\'', '>', '/', ';', ' ', '\t']).next()?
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
    let (encoding, offset) = match detect_encoding(bytes) {
        Detected::WithOffset(encoding, offset) => (encoding, offset),
        Detected::Undeclared => (undeclared_encoding(bytes), 0),
    };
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

    #[test]
    fn utf8_text_that_mentions_another_charset_stays_utf8() {
        for text in [
            "Use `<meta charset=\"iso-8859-1\">` here: café 日本",
            "{\"textContent\": \"charset=latin1 café\"}",
        ] {
            assert_eq!(decode_text(text.as_bytes()), text);
        }
        // All-ASCII bytes say nothing: the label decides ("日本").
        let bytes = b"<meta charset=\"iso-2022-jp\">\x1b$BF|K\\\x1b(B";
        assert_eq!(decode_text(bytes), "<meta charset=\"iso-2022-jp\">日本");
    }

    #[test]
    fn undeclared_legacy_text_is_windows_1252() {
        assert_eq!(decode_text(b"Jos\xe9"), "José");
        assert_eq!(decode_text(b"Jos\xe9,M\xfcnchen"), "José,München");
        // One damaged byte does not turn a UTF-8 text into mojibake.
        assert_eq!(decode_text(b"caf\xc3\xa9 \xe9"), "café \u{FFFD}");
        // Nor is a declared encoding second-guessed.
        assert_eq!(
            decode_text(b"<meta charset=\"utf-8\">Jos\xe9."),
            "<meta charset=\"utf-8\">Jos\u{FFFD}."
        );
    }

    #[test]
    fn a_readable_utf16_declaration_is_not_utf16() {
        // A declaration the ASCII sniffer could read means the bytes are not
        // UTF-16 (which would interleave NULs). Decoding them as UTF-16
        // turned the whole note into CJK garbage; WHATWG maps it to UTF-8.
        for label in ["utf-16", "UTF-16LE", "utf-16be"] {
            let html = format!("<meta charset=\"{label}\"><p>héllo</p>");
            assert_eq!(decode_text(html.as_bytes()), html, "{label}");
        }
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><note>ok</note>";
        assert_eq!(decode_text(xml.as_bytes()), xml);
    }

    #[test]
    fn replacement_labels_do_not_erase_the_document() {
        // `iso-2022-kr` and friends resolve to the WHATWG replacement
        // encoding, which decodes any input to a single U+FFFD.
        for label in ["iso-2022-kr", "csiso2022kr", "hz-gb-2312", "iso-2022-cn"] {
            let html = format!("<meta charset=\"{label}\"><p>body text</p>");
            let decoded = decode_text(html.as_bytes());
            assert!(decoded.contains("body text"), "{label}: {decoded:?}");
        }
    }

    #[test]
    fn hostile_declarations_do_not_panic() {
        for bytes in [
            &b""[..],
            b"\xEF\xBB",
            b"\xFF",
            b"\xFE\xFF\x00",
            b"charset",
            b"charset=",
            b"encoding=\"",
            b"<meta charset='",
            b"\xe9charset=\xe9\xe9",
            b"charset=utf-8charset=charset=",
        ] {
            let _ = decode_text(bytes);
        }
        let long = format!("{}<meta charset=\"gbk\">", " ".repeat(DECLARATION_BYTES));
        // Past the sniff window: plain UTF-8.
        assert_eq!(decode_text(long.as_bytes()), long);
    }

    #[test]
    fn utf16be_bom_decodes() {
        assert_eq!(decode_text(&[0xFE, 0xFF, 0, b'o', 0, b'k']), "ok");
    }
}
