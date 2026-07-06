use crate::parse::scanner::{scan, Span};
use crate::parse::DocMeta;

/// Extract `[[wikilinks]]` and `#tags` from `markdown`.
///
/// Delegates the code-skip state machine to the shared
/// [`scanner`](crate::parse::scanner) so this, `parse_one`, `rewrite_text` and
/// `render` can never again disagree about "what counts as inside code".
/// Wikilinks and tags inside code (inline spans or fenced blocks) are silently
/// ignored, matching Obsidian-compatible behaviour. `![[embeds]]` are captured
/// as wikilink targets too (the graph/link index treats an embed as a link).
///
/// #39: YAML frontmatter (`---` delimited block at file start) is excluded from
/// scanning so `status: #active` doesn't become a tag and `[[...]]` in YAML
/// doesn't become a wikilink.
pub fn extract(markdown: &str) -> DocMeta {
    let mut wikilinks = Vec::new();
    let mut tags = Vec::new();

    let body = skip_frontmatter(markdown);
    scan(body, |span| match span {
        Span::Link(link) => {
            // Strip alias (after the first `|`); keep any #heading/^block suffix
            // as part of the raw target, matching prior behaviour.
            let target = link.inner.split('|').next().unwrap_or(link.inner).trim();
            if !target.is_empty() {
                wikilinks.push(target.to_owned());
            }
        }
        Span::Tag { name, .. } => tags.push(name.to_owned()),
        Span::Text(_) => {}
    });

    DocMeta { wikilinks, tags }
}

/// If `s` starts with a YAML frontmatter block (`---\n` … `\n---\n` or
/// `\n...\n`), return the portion of `s` after the closing delimiter.
/// Otherwise return `s` unchanged.
fn skip_frontmatter(s: &str) -> &str {
    let bytes = s.as_bytes();
    if bytes.len() < 4 || &bytes[..4] != b"---\n" {
        return s;
    }
    // `pos` sits at the start of each subsequent line. Scan forward until a
    // line that opens with the closing delimiter (`---` or `...`); everything
    // after it is the body. Multi-line frontmatter (the common case) is fully
    // skipped — the previous version `break`ed on the first non-delimiter line,
    // so only single-content-line frontmatter was ever excluded.
    let is_delim = |p: usize| {
        p + 3 <= bytes.len() && (&bytes[p..p + 3] == b"---" || &bytes[p..p + 3] == b"...")
    };
    let mut pos = 4;
    while pos < bytes.len() {
        if is_delim(pos) {
            let mut end = pos + 3;
            while end < bytes.len() && bytes[end] != b'\n' {
                end += 1;
            }
            if end < bytes.len() {
                end += 1; // consume the delimiter line's newline
            }
            return &s[end..];
        }
        // Advance to the start of the next line.
        while pos < bytes.len() && bytes[pos] != b'\n' {
            pos += 1;
        }
        if pos < bytes.len() {
            pos += 1;
        }
    }
    // No closing delimiter: malformed frontmatter, scan the whole document.
    s
}

/// Extract leading `---`-fenced frontmatter and parse the simple top-level
/// `key: value` subset — enough for the `[key]` / `[key:value]` search
/// operators and the metadata cache. Nested maps and list values are ignored.
/// Hand-rolled to avoid the unmaintained `serde_yaml` crate; the property
/// operators only ever do string key-exists / key-equals checks, so the full
/// YAML model is overkill.
pub(crate) fn extract_frontmatter(
    content: &str,
) -> Option<std::collections::HashMap<String, String>> {
    let body = content.trim_start();
    let mut lines = body.lines();
    if lines.next()? != "---" {
        return None;
    }
    let mut block = String::new();
    let mut closed = false;
    for line in lines {
        if line == "---" {
            closed = true;
            break;
        }
        block.push_str(line);
        block.push('\n');
    }
    if !closed {
        return None;
    }

    let mut map = std::collections::HashMap::new();
    for line in block.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
            continue; // blank, comment, or list item
        }
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        // Strip one layer of surrounding quotes if present.
        let val = val.trim().trim_matches('"').trim_matches('\'').trim();
        map.insert(key.to_owned(), val.to_owned());
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::extract;

    #[test]
    fn multiline_frontmatter_tags_and_links_are_excluded() {
        // #2: the previous guard `break`ed on the first non-delimiter line, so
        // real multi-line frontmatter was scanned in full and its tags/links
        // leaked into the index. A tag/link in the body must still be captured.
        let md = "---\ntitle: X\nstatus: #active\nref: [[Secret]]\n---\nbody #real [[Note]]\n";
        let meta = extract(md);
        assert!(
            !meta.tags.iter().any(|t| t == "active"),
            "frontmatter tag leaked: {:?}",
            meta.tags
        );
        assert!(
            !meta.wikilinks.iter().any(|w| w == "Secret"),
            "frontmatter link leaked: {:?}",
            meta.wikilinks
        );
        assert!(meta.tags.iter().any(|t| t == "real"), "body tag missing");
        assert!(
            meta.wikilinks.iter().any(|w| w == "Note"),
            "body link missing"
        );
    }

    #[test]
    fn empty_frontmatter_is_skipped() {
        let meta = extract("---\n---\nbody #tag\n");
        assert_eq!(meta.tags, vec!["tag".to_string()]);
    }

    #[test]
    fn no_frontmatter_is_scanned_whole() {
        let meta = extract("# Heading\n#tag and [[Link]]\n");
        assert!(meta.tags.iter().any(|t| t == "tag"));
        assert!(meta.wikilinks.iter().any(|w| w == "Link"));
    }
}
