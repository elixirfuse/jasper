//! Graph configuration: a hand-rolled read of the EDN subset a
//! `logseq/config.edn` file uses (port of `config.ts`). Only top-level
//! map keys are read; values are strings, keyword atoms, or set/map
//! collections of keywords and strings.

use super::paths::FilenameFormat;
use std::collections::HashSet;

/// The parts of a graph's config the importer acts on.
#[derive(Debug, Clone)]
pub(crate) struct GraphConfig {
    pub pages_directory: String,
    pub journals_directory: String,
    pub whiteboards_directory: String,
    pub filename_format: FilenameFormat,
    pub journal_file_name_format: Option<String>,
    pub journal_page_title_format: Option<String>,
    pub comma_separated_properties: HashSet<String>,
}

#[derive(Debug, Clone)]
struct EdnToken {
    kind: TokenKind,
    value: String,
    depth: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokenKind {
    Atom,
    Str,
    Open,
    Close,
}

fn read_string(input: &str, start: usize) -> (String, usize) {
    let bytes = input.as_bytes();
    let mut value = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        let Some(ch) = input[i..].chars().next() else {
            break;
        };
        i += ch.len_utf8();
        if ch == '"' {
            return (value, i);
        }
        if ch != '\\' {
            value.push(ch);
            continue;
        }
        let Some(escaped) = input[i..].chars().next() else {
            break;
        };
        i += escaped.len_utf8();
        if escaped == 'u'
            && bytes
                .get(i..i + 4)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit))
        {
            if let Ok(hex) = std::str::from_utf8(&bytes[i..i + 4]) {
                if let Ok(code) = u32::from_str_radix(hex, 16) {
                    if let Some(c) = char::from_u32(code) {
                        value.push(c);
                        i += 4;
                        continue;
                    }
                }
            }
        }
        value.push(match escaped {
            'b' => '\u{0008}',
            'f' => '\u{000C}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            other => other,
        });
    }
    (value, i)
}

fn tokenize(input: &str) -> Vec<EdnToken> {
    let bytes = input.as_bytes();
    let mut tokens: Vec<EdnToken> = Vec::new();
    let mut stack: Vec<u8> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = bytes[i];
        if ch.is_ascii_whitespace() || ch == b',' {
            i += 1;
            continue;
        }
        if ch == b';' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if ch == b'"' {
            let (value, end) = read_string(input, i);
            tokens.push(EdnToken {
                kind: TokenKind::Str,
                value,
                depth: stack.len(),
            });
            i = end;
            continue;
        }
        if ch == b'{' || ch == b'[' || ch == b'(' {
            tokens.push(EdnToken {
                kind: TokenKind::Open,
                value: (ch as char).to_string(),
                depth: stack.len(),
            });
            stack.push(ch);
            i += 1;
            continue;
        }
        if ch == b'}' || ch == b']' || ch == b')' {
            stack.pop();
            tokens.push(EdnToken {
                kind: TokenKind::Close,
                value: (ch as char).to_string(),
                depth: stack.len(),
            });
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() {
            let c = bytes[i];
            if c.is_ascii_whitespace()
                || matches!(
                    c,
                    b',' | b';' | b'{' | b'}' | b'[' | b']' | b'(' | b')' | b'"'
                )
            {
                break;
            }
            i += 1;
        }
        tokens.push(EdnToken {
            kind: TokenKind::Atom,
            value: input[start..i].to_string(),
            depth: stack.len(),
        });
    }
    tokens
}

/// The token directly after a top-level `:key` atom.
fn top_level_value<'a>(tokens: &'a [EdnToken], key: &str) -> Option<(usize, &'a EdnToken)> {
    let index = tokens.iter().position(|token| {
        token.depth == 1 && token.kind == TokenKind::Atom && token.value == format!(":{key}")
    })?;
    let value = tokens.get(index + 1)?;
    Some((index + 1, value))
}

fn scalar(tokens: &[EdnToken], key: &str) -> Option<String> {
    let (_, found) = top_level_value(tokens, key)?;
    match found.kind {
        TokenKind::Atom => Some(
            found
                .value
                .strip_prefix(':')
                .unwrap_or(&found.value)
                .to_string(),
        ),
        TokenKind::Str => Some(found.value.clone()),
        _ => None,
    }
}

fn collection(tokens: &[EdnToken], key: &str) -> Vec<String> {
    let Some((mut index, token)) = top_level_value(tokens, key) else {
        return Vec::new();
    };
    // A `#{...}` set arrives as the atom `#` followed by an open brace.
    if token.kind == TokenKind::Atom && token.value == "#" {
        if let Some(next) = tokens.get(index + 1) {
            if next.kind == TokenKind::Open && next.value == "{" {
                index += 1;
                return read_collection(tokens, index);
            }
        }
        return Vec::new();
    }
    if token.kind == TokenKind::Open && (token.value == "[" || token.value == "{") {
        return read_collection(tokens, index);
    }
    Vec::new()
}

fn read_collection(tokens: &[EdnToken], open_index: usize) -> Vec<String> {
    let open = &tokens[open_index];
    let mut values = Vec::new();
    for token in tokens.iter().skip(open_index + 1) {
        if token.kind == TokenKind::Close && token.depth == open.depth {
            break;
        }
        if token.depth != open.depth + 1 {
            continue;
        }
        match token.kind {
            TokenKind::Str => values.push(token.value.clone()),
            TokenKind::Atom if token.value.starts_with(':') => {
                values.push(token.value[1..].to_string())
            }
            _ => {}
        }
    }
    values
}

fn directory(value: Option<String>, fallback: &str) -> String {
    let Some(value) = value else {
        return fallback.to_string();
    };
    let normalized = value.replace('\\', "/");
    let parts: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() || parts.contains(&"..") {
        return fallback.to_string();
    }
    parts.join("/")
}

pub(crate) fn parse_logseq_config(content: &str) -> GraphConfig {
    let tokens = tokenize(content);
    let raw_filename_format = scalar(&tokens, "file/name-format");
    GraphConfig {
        pages_directory: directory(scalar(&tokens, "pages-directory"), "pages"),
        journals_directory: directory(scalar(&tokens, "journals-directory"), "journals"),
        whiteboards_directory: directory(scalar(&tokens, "whiteboards-directory"), "whiteboards"),
        filename_format: if raw_filename_format.as_deref() == Some("triple-lowbar") {
            FilenameFormat::TripleLowbar
        } else {
            FilenameFormat::Legacy
        },
        journal_file_name_format: scalar(&tokens, "journal/file-name-format"),
        journal_page_title_format: scalar(&tokens, "journal/page-title-format"),
        comma_separated_properties: collection(&tokens, "property/separated-by-commas")
            .into_iter()
            .map(|property| property.to_lowercase())
            .collect(),
    }
}

pub(crate) fn default_logseq_config() -> GraphConfig {
    GraphConfig {
        filename_format: FilenameFormat::TripleLowbar,
        ..parse_logseq_config("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_graph_config() {
        let config = parse_logseq_config(
            "{:preferred-format \"Markdown\"\n :file/name-format :triple-lowbar\n \
             :journal/file-name-format \"yyyy_MM_dd\"\n :journal/page-title-format \"MMM do, yyyy\"\n \
             :property/separated-by-commas #{:authors}}",
        );
        assert_eq!(config.pages_directory, "pages");
        assert_eq!(config.journals_directory, "journals");
        assert_eq!(config.filename_format, FilenameFormat::TripleLowbar);
        assert_eq!(
            config.journal_file_name_format.as_deref(),
            Some("yyyy_MM_dd")
        );
        assert_eq!(
            config.journal_page_title_format.as_deref(),
            Some("MMM do, yyyy")
        );
        assert!(config.comma_separated_properties.contains("authors"));
    }

    #[test]
    fn empty_config_takes_defaults() {
        let config = default_logseq_config();
        assert_eq!(config.pages_directory, "pages");
        assert_eq!(config.journals_directory, "journals");
        assert_eq!(config.whiteboards_directory, "whiteboards");
        assert_eq!(config.filename_format, FilenameFormat::TripleLowbar);
        assert_eq!(config.journal_file_name_format, None);
        assert!(config.comma_separated_properties.is_empty());
    }

    #[test]
    fn legacy_filename_format() {
        let config = parse_logseq_config("{:file/name-format :legacy}");
        assert_eq!(config.filename_format, FilenameFormat::Legacy);
    }

    #[test]
    fn custom_directories_and_comments() {
        let config = parse_logseq_config(
            "; a comment\n{:pages-directory \"notes\"\n :journals-directory \"daily\"\n \
             :whiteboards-directory \"boards\"}",
        );
        assert_eq!(config.pages_directory, "notes");
        assert_eq!(config.journals_directory, "daily");
        assert_eq!(config.whiteboards_directory, "boards");
    }

    #[test]
    fn unsafe_directory_values_fall_back() {
        let config = parse_logseq_config("{:pages-directory \"../escape\"}");
        assert_eq!(config.pages_directory, "pages");
        let config = parse_logseq_config("{:pages-directory \"\"}");
        assert_eq!(config.pages_directory, "pages");
    }
}
