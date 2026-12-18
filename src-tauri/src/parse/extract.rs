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
/// `\n...\n`, LF or CRLF), return the portion of `s` after the closing delimiter.
/// Otherwise return `s` unchanged.
pub(crate) fn skip_frontmatter(s: &str) -> &str {
    // CRLF too: `extract_frontmatter` and the plugin metadata parser already
    // accept a `---\r\n` opener, so rejecting it here rendered and indexed
    // that YAML as body text.
    let Some(rest) = s
        .strip_prefix("---\n")
        .or_else(|| s.strip_prefix("---\r\n"))
    else {
        return s;
    };
    // The block ends at the first line that IS a fence (`---` or `...`, minus
    // its line ending). A line that only starts with one (`----`, `---x`) is
    // not a fence: `extract_frontmatter` agrees, and before this the body
    // began mid-YAML on such a line.
    let mut end = s.len() - rest.len();
    for line in rest.split_inclusive('\n') {
        end += line.len();
        let fence = line.strip_suffix('\n').unwrap_or(line);
        let fence = fence.strip_suffix('\r').unwrap_or(fence);
        if fence == "---" || fence == "..." {
            return &s[end..];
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
    let mut block_lines: Vec<&str> = Vec::new();
    let mut closed = false;
    for line in &mut lines {
        if line == "---" {
            closed = true;
            break;
        }
        block_lines.push(line);
    }
    if !closed {
        return None;
    }

    let mut map = std::collections::HashMap::new();
    let mut i = 0usize;
    while i < block_lines.len() {
        let line = block_lines[i].trim();
        if line.is_empty() || line.starts_with('#') {
            i += 1;
            continue;
        }
        // Skip list items that aren't consumed by a parent list key.
        if line.starts_with('-') {
            i += 1;
            continue;
        }
        let Some((key, val)) = line.split_once(':') else {
            i += 1;
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            i += 1;
            continue;
        }
        let val = val.trim();

        // Flow-style list: `tags: [one, two, three]` or `tags: ["one", "two"]`
        if (val.starts_with('[') && val.ends_with(']')) || val.is_empty() {
            let is_list_key = matches!(key, "tags" | "aliases" | "cssclasses");
            let mut items: Vec<String> = Vec::new();

            // Collect flow-style items: `[a, b, c]`.
            if val.starts_with('[') && val.ends_with(']') {
                let inner = &val[1..val.len() - 1];
                for item in inner.split(',') {
                    let item = item.trim().trim_matches('"').trim_matches('\'').trim();
                    if !item.is_empty() {
                        items.push(item.to_owned());
                    }
                }
            }

            // Collect block-style items: following indented `- item` lines.
            if is_list_key {
                i += 1;
                while i < block_lines.len() {
                    let next = block_lines[i].trim();
                    if next.starts_with("- ") || next.starts_with("-\t") {
                        let item = next[1..].trim().trim_matches('"').trim_matches('\'').trim();
                        if !item.is_empty() {
                            items.push(item.to_owned());
                        }
                        i += 1;
                    } else if next.is_empty() || next.starts_with('#') {
                        i += 1;
                        continue;
                    } else {
                        break;
                    }
                }
                // Store as comma-joined string so callers can split.
                map.insert(key.to_owned(), items.join(", "));
                continue;
            }
        }

        // Simple key: value — strip one layer of surrounding quotes.
        let val = val.trim_matches('"').trim_matches('\'').trim();
        map.insert(key.to_owned(), val.to_owned());
        i += 1;
    }
    Some(map)
}

/// The keys of `map` (an [`extract_frontmatter`] result) in the order they
/// appear in `raw`, the YAML between the fences. The map is a `HashMap`, so
/// without this a properties panel lists keys in a different order on every
/// launch; Obsidian lists them in file order. Keys are read with the same rule
/// as `extract_frontmatter` (trimmed line, first `:`). A key not found in
/// `raw` goes last, sorted, so the order is always stable.
pub(crate) fn frontmatter_key_order(
    raw: Option<&str>,
    map: &std::collections::HashMap<String, String>,
) -> Vec<String> {
    let mut keys: Vec<String> = Vec::with_capacity(map.len());
    for line in raw.unwrap_or("").lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('-') {
            continue;
        }
        let Some((key, _)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if map.contains_key(key) && !keys.iter().any(|k| k == key) {
            keys.push(key.to_owned());
        }
    }
    let mut rest: Vec<String> = map
        .keys()
        .filter(|k| !keys.iter().any(|seen| seen == *k))
        .cloned()
        .collect();
    rest.sort();
    keys.extend(rest);
    keys
}

/// Each top-level key's value type as Obsidian infers it when the vault has no
/// `types.json` entry: `list` (block `- x` items or a `[..]` flow list),
/// `checkbox`, `number`, `date`, `datetime`, else `text`. Keys missing from
/// `map` are skipped. The frontmatter map flattens lists into "a, b", so the
/// type has to come from the raw YAML.
pub(crate) fn frontmatter_key_kinds(
    raw: Option<&str>,
    map: &std::collections::HashMap<String, String>,
) -> std::collections::HashMap<String, String> {
    let lines: Vec<&str> = raw.unwrap_or("").lines().collect();
    let mut kinds = std::collections::HashMap::new();
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with([' ', '\t', '-', '#']) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if !map.contains_key(key) || kinds.contains_key(key) {
            continue;
        }
        let value = value.trim();
        let kind = if value.is_empty() {
            let next = lines[i + 1..]
                .iter()
                .map(|l| l.trim())
                .find(|l| !l.is_empty());
            if next.is_some_and(|l| l.starts_with('-')) {
                "list"
            } else {
                "text"
            }
        } else {
            scalar_kind(value)
        };
        kinds.insert(key.to_owned(), kind.to_owned());
    }
    kinds
}

fn scalar_kind(value: &str) -> &'static str {
    let b = value.as_bytes();
    let digits =
        |r: std::ops::Range<usize>| b.get(r).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    let is_date = b.len() >= 10
        && digits(0..4)
        && b[4] == b'-'
        && digits(5..7)
        && b[7] == b'-'
        && digits(8..10);
    if value.starts_with('[') {
        "list"
    } else if value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false") {
        "checkbox"
    } else if is_date && b.len() == 10 {
        "date"
    } else if is_date && (b[10] == b'T' || b[10] == b' ') && b.len() >= 16 {
        "datetime"
    } else if value.parse::<f64>().is_ok_and(f64::is_finite) {
        "number"
    } else {
        "text"
    }
}

#[cfg(test)]
mod tests {
    use super::extract;

    #[test]
    fn frontmatter_key_kinds_follow_obsidian_inference() {
        let raw = "title: Markdown Test\ntags:\n  - test\n  - render\nrating: 4\nscore: -2.5\n\
                   done: true\nwhen: 2026-12-17\nat: 2026-12-17T09:30\nflow: [a, b]\n\
                   quoted: \"4\"\nempty:\nlast: x";
        let md = format!("---\n{raw}\n---\nbody");
        let map = super::extract_frontmatter(&md).expect("frontmatter");
        let kinds = super::frontmatter_key_kinds(Some(raw), &map);
        let kind = |k: &str| kinds.get(k).map(String::as_str);
        assert_eq!(kind("title"), Some("text"));
        assert_eq!(kind("tags"), Some("list"));
        assert_eq!(kind("rating"), Some("number"));
        assert_eq!(kind("score"), Some("number"));
        assert_eq!(kind("done"), Some("checkbox"));
        assert_eq!(kind("when"), Some("date"));
        assert_eq!(kind("at"), Some("datetime"));
        assert_eq!(kind("flow"), Some("list"));
        assert_eq!(kind("quoted"), Some("text"));
        assert_eq!(kind("empty"), map.contains_key("empty").then_some("text"));
    }

    #[test]
    fn frontmatter_keys_come_back_in_file_order() {
        let raw = "title: Markdown Test\ntags:\n  - test\n  - render\nstatus: draft\nrating: 4";
        let md = format!("---\n{raw}\n---\nbody");
        let map = super::extract_frontmatter(&md).expect("frontmatter");
        assert_eq!(
            super::frontmatter_key_order(Some(raw), &map),
            ["title", "tags", "status", "rating"]
        );
        // A key the raw text does not show still comes back, last and sorted.
        let mut extra = map.clone();
        extra.insert("zeta".into(), "1".into());
        extra.insert("alpha".into(), "1".into());
        assert_eq!(
            super::frontmatter_key_order(Some(raw), &extra),
            ["title", "tags", "status", "rating", "alpha", "zeta"]
        );
        assert_eq!(super::frontmatter_key_order(None, &map).len(), 4);
    }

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
