use crate::parse::scanner::{scan, split_alias, Span};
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
            let target = split_alias(link.inner).0.trim();
            if !target.is_empty() {
                wikilinks.push(target.to_owned());
            }
        }
        Span::Tag { name, .. } => tags.push(name.to_owned()),
        Span::Text(_) => {}
    });

    DocMeta { wikilinks, tags }
}

/// `s` without the byte order mark that Windows editors put first in a file. It
/// is no text and no white space to Rust, so a check of the first line must take
/// it off, and a writer must put it back first.
pub(crate) fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// If `s` starts with a YAML frontmatter block (`---\n` … `\n---\n` or
/// `\n...\n`, LF or CRLF), return the portion of `s` after the closing delimiter.
/// Otherwise return `s`, without a byte order mark.
pub(crate) fn skip_frontmatter(s: &str) -> &str {
    let s = strip_bom(s);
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
/// operators and the metadata cache. Nested maps, block texts and list values
/// are ignored: an indented line never defines a key.
/// Hand-rolled to avoid the unmaintained `serde_yaml` crate; the property
/// operators only ever do string key-exists / key-equals checks, so the full
/// YAML model is overkill.
pub(crate) fn extract_frontmatter(
    content: &str,
) -> Option<std::collections::HashMap<String, String>> {
    let body = strip_bom(content).trim_start();
    let mut lines = body.lines();
    if lines.next()? != "---" {
        return None;
    }
    let mut block_lines: Vec<&str> = Vec::new();
    let mut closed = false;
    for line in &mut lines {
        // `...` closes the block too, as in `skip_frontmatter`.
        if line == "---" || line == "..." {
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
        if line.is_empty() || line.starts_with('#') || block_lines[i].starts_with([' ', '\t']) {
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

/// The tags in the frontmatter's top-level `tags` / `tag` key, without `#`: a
/// block list, a `[a, b]` list, or text split at commas and spaces, the same
/// shapes the tag rename rewrites.
pub(crate) fn frontmatter_tags(content: &str) -> Vec<String> {
    let content = strip_bom(content).trim_start();
    let fm = &content[..content.len() - skip_frontmatter(content).len()];
    let mut tags = Vec::new();
    let mut in_tags = false;
    for line in fm.lines().skip(1) {
        let item = line.trim_start();
        let value = if let Some(v) = item.strip_prefix("- ").or_else(|| item.strip_prefix("-\t")) {
            v
        } else if item.is_empty() || line.starts_with([' ', '\t', '#']) {
            continue;
        } else {
            let (key, v) = line.split_once(':').unwrap_or((line, ""));
            let key = key.trim().trim_matches(['"', '\'']);
            in_tags = key.eq_ignore_ascii_case("tags") || key.eq_ignore_ascii_case("tag");
            v
        };
        if !in_tags {
            continue;
        }
        // `a # note`: the rest is a YAML comment.
        let value = value.split(" # ").next().unwrap_or(value);
        tags.extend(
            value
                .split(|c: char| c == ',' || c.is_whitespace())
                .map(|t| t.trim_matches(['[', ']', '"', '\'']))
                .map(|t| t.strip_prefix('#').unwrap_or(t))
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
        );
    }
    tags
}

/// The keys of `map` (an [`extract_frontmatter`] result) in the order they
/// appear in `raw`, the YAML between the fences. The map is a `HashMap`, so
/// without this a properties panel lists keys in a different order on every
/// launch; Obsidian lists them in file order. Keys are read with the same rule
/// as `extract_frontmatter` (unindented line, first `:`). A key not found in
/// `raw` goes last, sorted, so the order is always stable.
pub(crate) fn frontmatter_key_order(
    raw: Option<&str>,
    map: &std::collections::HashMap<String, String>,
) -> Vec<String> {
    let mut keys: Vec<String> = Vec::with_capacity(map.len());
    for line in raw.unwrap_or("").lines() {
        if line.trim().is_empty() || line.starts_with([' ', '\t', '-', '#']) {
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
    fn indented_lines_are_not_top_level_keys() {
        let raw = "title: Real\nauthor:\n  name: X\n  title: Dr\nsummary: |\n  a: b\n\tc: d\n\
                   tags:\n  - one\nstatus: done";
        let map = super::extract_frontmatter(&format!("---\n{raw}\n---\n")).expect("frontmatter");
        let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["author", "status", "summary", "tags", "title"]);
        assert_eq!(map["title"], "Real");
        assert_eq!(map["tags"], "one");
        // `title` sits where the top-level key is, not where a nested one is.
        let raw = "author:\n  title: Dr\n  status: x\nstatus: done\ntitle: Real";
        let map = super::extract_frontmatter(&format!("---\n{raw}\n---\n")).expect("frontmatter");
        assert_eq!(
            super::frontmatter_key_order(Some(raw), &map),
            ["author", "status", "title"]
        );
    }

    #[test]
    fn dots_close_the_frontmatter() {
        let map = super::extract_frontmatter("---\ntitle: x\n...\nBody: text\n---\nq")
            .expect("frontmatter");
        assert_eq!(map.len(), 1);
        assert_eq!(map["title"], "x");
        assert!(super::extract_frontmatter("---\r\ntitle: x\r\n...\r\nq").is_some());
    }

    #[test]
    fn frontmatter_tags_read_every_shape() {
        let tags = |fm: &str| super::frontmatter_tags(&format!("---\n{fm}\n---\n- body #x\n"));
        assert_eq!(tags("tags: [work, \"#home\"]"), ["work", "home"]);
        assert_eq!(tags("tags:\n  - work # why\n  - 'a/b'"), ["work", "a/b"]);
        assert_eq!(tags("Tags:\n- work\nother:\n- no"), ["work"]);
        assert_eq!(tags("tag: x, y z"), ["x", "y", "z"]);
        assert!(tags("meta:\n  tags: no\ntitle: tags").is_empty());
        assert!(super::frontmatter_tags("tags: [no]\n").is_empty());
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
