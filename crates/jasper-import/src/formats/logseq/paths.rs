//! Logseq page-name decoding: percent escapes and the namespace
//! separators a graph's `file/name-format` selects (port of `paths.ts`).

/// How a graph encodes namespace slashes inside file names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilenameFormat {
    /// `___` separates namespace levels (the modern default).
    TripleLowbar,
    /// `.` separates namespace levels (legacy graphs).
    Legacy,
}

/// Decode `%xx` runs; a run that is not valid UTF-8 stays as written
/// (the reference's try/catch fallback).
pub(crate) fn decode_logseq_name(name: &str) -> String {
    let bytes = name.as_bytes();
    let is_hex = |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_hexdigit());
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && is_hex(bytes.get(i + 1)) && is_hex(bytes.get(i + 2)) {
            // Collect the whole contiguous escape run so multi-byte
            // UTF-8 sequences decode as one unit.
            let start = i;
            while i < bytes.len()
                && bytes[i] == b'%'
                && is_hex(bytes.get(i + 1))
                && is_hex(bytes.get(i + 2))
            {
                i += 3;
            }
            let mut decoded = Vec::with_capacity((i - start) / 3);
            let mut at = start;
            while at < i {
                decoded.push(u8::from_str_radix(&name[at + 1..at + 3], 16).unwrap_or(b'%'));
                at += 3;
            }
            match String::from_utf8(decoded) {
                Ok(text) => out.extend_from_slice(text.as_bytes()),
                Err(_) => out.extend_from_slice(&bytes[start..i]),
            }
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The page path a file name stands for: namespace separators become
/// slashes, percent escapes decode, and empty segments drop.
pub(crate) fn namespace_to_path(filename_body: &str, format: FilenameFormat) -> String {
    let separated = match format {
        FilenameFormat::TripleLowbar => filename_body.replace("___", "/"),
        FilenameFormat::Legacy => filename_body.replace('.', "/"),
    };
    let decoded = decode_logseq_name(&separated);
    match format {
        FilenameFormat::TripleLowbar => decoded
            .split('/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("/"),
        FilenameFormat::Legacy => decoded,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_escapes_in_runs() {
        assert_eq!(decode_logseq_name("Encoded%3AColon"), "Encoded:Colon");
        assert_eq!(decode_logseq_name("Ask%3F%20Me"), "Ask? Me");
        assert_eq!(decode_logseq_name("caf%C3%A9"), "café");
        // A lone percent is not an escape.
        assert_eq!(decode_logseq_name("100%"), "100%");
        assert_eq!(decode_logseq_name("plain"), "plain");
    }

    #[test]
    fn namespaces_split_on_triple_lowbar() {
        assert_eq!(
            namespace_to_path("area___dynamic programming", FilenameFormat::TripleLowbar),
            "area/dynamic programming"
        );
        assert_eq!(
            namespace_to_path("a___b___c", FilenameFormat::TripleLowbar),
            "a/b/c"
        );
        // Empty segments drop.
        assert_eq!(namespace_to_path("a___", FilenameFormat::TripleLowbar), "a");
    }

    #[test]
    fn legacy_splits_on_dots() {
        assert_eq!(
            namespace_to_path("area.project", FilenameFormat::Legacy),
            "area/project"
        );
        assert_eq!(
            namespace_to_path("Encoded%3AColon", FilenameFormat::Legacy),
            "Encoded:Colon"
        );
    }
}
