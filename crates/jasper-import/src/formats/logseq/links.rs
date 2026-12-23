//! Link rewrites: markdown links to wikilinks, tag retention, alias
//! retargeting, and the planned-page rewrite that points every
//! `[[source name]]` at its imported path (port of `links.ts`).

use super::codescope::outside_markdown_code;
use super::paths::{namespace_to_path, FilenameFormat};
use crate::scan::ForwardFind;
use crate::util::sanitize_tag;
use std::collections::{HashMap, HashSet};

/// Longest `[[...]]` / `#[[...]]` body the rewrites look at. Page names
/// are file names or `title::` values, far below this; a longer body
/// stays as written. Without it, every `[[` sharing one far `]]` parsed
/// and lowercased the rest of the note, which was quadratic.
const MAX_LINK_INNER_BYTES: usize = 4096;

/// `[display]([[target]])` becomes `[[first target segment|display]]`.
pub(crate) fn convert_alias_links(content: &str) -> String {
    outside_markdown_code(content, &mut |segment| {
        let bytes = segment.as_bytes();
        let mut out = String::with_capacity(segment.len());
        let mut close_bracket = ForwardFind::new("]");
        let mut close_alias = ForwardFind::new("]])");
        let mut i = 0usize;
        while i < bytes.len() {
            // `\[([^\]]+)\]\(\[\[([^\]]+)\]\]\)`
            if bytes[i] == b'[' {
                if let Some(close) = close_bracket.find(segment, i).map(|p| p - i) {
                    let display = &segment[i + 1..i + close];
                    if !display.contains(']') {
                        let after = &segment[i + close + 1..];
                        let rest_at = i + close + 4;
                        if after.starts_with("([[") {
                            let rest = &segment[rest_at..];
                            if let Some(end) =
                                close_alias.find(segment, rest_at).map(|p| p - rest_at)
                            {
                                let target = &rest[..end];
                                let first = target.split('|').next().unwrap_or(target);
                                out.push_str("[[");
                                out.push_str(first);
                                out.push('|');
                                out.push_str(display);
                                out.push_str("]]");
                                i += close + 1 + 3 + end + 3;
                                continue;
                            }
                        }
                    }
                }
            }
            let ch_len = segment[i..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            out.push_str(&segment[i..i + ch_len]);
            i += ch_len;
        }
        out
    })
}

fn retained_tag(name: &str) -> String {
    let dashed: String = name
        .chars()
        .map(|c| if c.is_whitespace() { '-' } else { c })
        .collect();
    // Collapse runs of `-`.
    let sanitized = sanitize_tag(&dashed, "");
    let mut out = String::with_capacity(sanitized.len());
    let mut last_dash = false;
    for c in sanitized.chars() {
        if c == '-' {
            if !last_dash {
                out.push(c);
            }
            last_dash = true;
        } else {
            out.push(c);
            last_dash = false;
        }
    }
    out
}

/// `#[[tags]]` become plain `#tags`; dropped tags vanish. Plain tags the
/// drop list names vanish too; the rest stay as written.
pub(crate) fn convert_tags(content: &str, drop_tags: &HashSet<String>) -> String {
    outside_markdown_code(content, &mut |segment| {
        let segment = convert_wiki_tags(segment, drop_tags);
        convert_plain_tags(&segment, drop_tags)
    })
}

fn is_tag_predecessor(c: Option<char>) -> bool {
    match c {
        None => true,
        Some(c) => c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '(' || c == '[',
    }
}

fn convert_wiki_tags(segment: &str, drop_tags: &HashSet<String>) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("]]");
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && bytes.get(i + 1) == Some(&b'[')
            && bytes.get(i + 2) == Some(&b'[')
            && is_tag_predecessor(if i == 0 {
                None
            } else {
                segment[..i].chars().next_back()
            })
        {
            if let Some(close) = closer
                .find(segment, i + 3)
                .map(|p| p - (i + 3))
                .filter(|close| *close <= MAX_LINK_INNER_BYTES)
            {
                let name = &segment[i + 3..i + 3 + close];
                let tag = retained_tag(name);
                if drop_tags.contains(name) || drop_tags.contains(&tag) {
                    i = i + 3 + close + 2;
                    continue;
                }
                if !tag.is_empty() {
                    out.push('#');
                    out.push_str(&tag);
                }
                i = i + 3 + close + 2;
                continue;
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// `#name` where name holds letters, marks, numbers, `_`, `/`, `-`.
fn is_tag_name_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '/' || c == '-'
}

fn convert_plain_tags(segment: &str, drop_tags: &HashSet<String>) -> String {
    let bytes = segment.as_bytes();
    let mut out = String::with_capacity(segment.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'#'
            && is_tag_predecessor(if i == 0 {
                None
            } else {
                segment[..i].chars().next_back()
            })
        {
            let mut j = i + 1;
            let mut name = String::new();
            while let Some(c) = segment[j..].chars().next() {
                if is_tag_name_char(c) {
                    name.push(c);
                    j += c.len_utf8();
                } else {
                    break;
                }
            }
            if !name.is_empty() && drop_tags.contains(&name) {
                i = j;
                continue;
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

pub(crate) struct LinkIndex<'a> {
    pub alias_map: &'a HashMap<String, String>,
}

/// Rewrites `[[alias]]` links to the alias's canonical page.
pub(crate) fn rewrite_alias_references(content: &str, index: &LinkIndex<'_>) -> String {
    if index.alias_map.is_empty() {
        return content.to_string();
    }
    outside_markdown_code(content, &mut |segment| {
        rewrite_wikilinks_with_aliases(segment, index.alias_map)
    })
}

fn rewrite_wikilinks_with_aliases(segment: &str, alias_map: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("]]");
    let mut i = 0usize;
    while i < segment.len() {
        // `(!?)\[\[([^\]]+)\]\]`
        let (bang_len, start) = if segment[i..].starts_with("![[") {
            (1, i + 1)
        } else if segment[i..].starts_with("[[") {
            (0, i)
        } else {
            (usize::MAX, i)
        };
        if bang_len != usize::MAX {
            if let Some(close) = closer
                .find(segment, start + 2)
                .map(|p| p - (start + 2))
                .filter(|close| *close <= MAX_LINK_INNER_BYTES)
            {
                let inner = &segment[start + 2..start + 2 + close];
                let bang = &segment[i..start];
                let (target, display) = match inner.find('|') {
                    Some(pipe) => (inner[..pipe].trim(), &inner[pipe + 1..]),
                    None => (inner.trim(), inner),
                };
                // Only a whole name matches, so `[[Page#heading]]` stays while
                // a page titled `Issue #12` is found.
                if let Some(canonical) = alias_map.get(&target.to_lowercase()) {
                    if canonical.to_lowercase() != target.to_lowercase() {
                        out.push_str(bang);
                        out.push_str("[[");
                        out.push_str(canonical);
                        out.push('|');
                        out.push_str(display);
                        out.push_str("]]");
                        i = start + 2 + close + 2;
                        continue;
                    }
                }
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// A planned link: the target path a source page name becomes.
#[derive(Debug, Clone)]
pub(crate) struct PlannedPageLink {
    pub target: String,
    pub display: Option<String>,
}

/// Rewrite `[[source]]` links (with optional `#anchor` and `|display`)
/// to their planned import paths.
pub(crate) fn rewrite_planned_page_links(
    content: &str,
    pages: &HashMap<String, PlannedPageLink>,
    filename_format: FilenameFormat,
) -> String {
    if pages.is_empty() {
        return content.to_string();
    }
    outside_markdown_code(content, &mut |segment| {
        rewrite_wikilinks_to_plans(segment, pages, filename_format)
    })
}

fn rewrite_wikilinks_to_plans(
    segment: &str,
    pages: &HashMap<String, PlannedPageLink>,
    filename_format: FilenameFormat,
) -> String {
    let mut out = String::with_capacity(segment.len());
    let mut closer = ForwardFind::new("]]");
    let mut i = 0usize;
    while i < segment.len() {
        let (bang_len, start) = if segment[i..].starts_with("![[") {
            (1, i + 1)
        } else if segment[i..].starts_with("[[") {
            (0, i)
        } else {
            (usize::MAX, i)
        };
        if bang_len != usize::MAX {
            if let Some(close) = closer
                .find(segment, start + 2)
                .map(|p| p - (start + 2))
                .filter(|close| *close <= MAX_LINK_INNER_BYTES)
            {
                let inner = &segment[start + 2..start + 2 + close];
                let found = planned_hash_name(inner, pages, filename_format).or_else(|| {
                    let (target, suffix, display) = parse_planned_inner(inner)?;
                    let source_key =
                        namespace_to_path(target.trim(), filename_format).to_lowercase();
                    Some((pages.get(&source_key)?, suffix, display))
                });
                if let Some((planned, suffix, display)) = found {
                    let bang_text = &segment[i..start];
                    out.push_str(bang_text);
                    out.push_str("[[");
                    out.push_str(&planned.target);
                    out.push_str(suffix);
                    let display = display.or_else(|| planned.display.clone());
                    if let Some(display) = display {
                        out.push('|');
                        out.push_str(&display);
                    }
                    out.push_str("]]");
                    i = start + 2 + close + 2;
                    continue;
                }
            }
        }
        let ch_len = segment[i..]
            .chars()
            .next()
            .map(|c| c.len_utf8())
            .unwrap_or(1);
        out.push_str(&segment[i..i + ch_len]);
        i += ch_len;
    }
    out
}

/// A page whose own name holds the `#` (`[[Issue #12]]`), which
/// `parse_planned_inner` would read as a heading of page `Issue`.
fn planned_hash_name<'p, 'a>(
    inner: &'a str,
    pages: &'p HashMap<String, PlannedPageLink>,
    filename_format: FilenameFormat,
) -> Option<(&'p PlannedPageLink, &'a str, Option<String>)> {
    let (name, display) = match inner.split_once('|') {
        Some((name, display)) => (name, Some(display)),
        None => (inner, None),
    };
    if !name.contains('#') || display.is_some_and(|d| d.is_empty() || d.contains(']')) {
        return None;
    }
    let planned = pages.get(&namespace_to_path(name.trim(), filename_format).to_lowercase())?;
    Some((planned, "", display.map(str::to_string)))
}

/// `(target, #suffix, |display)` of a wikilink inner (`[^\]|#]+` target).
fn parse_planned_inner(inner: &str) -> Option<(&str, &str, Option<String>)> {
    let bytes = inner.as_bytes();
    let mut target_end = 0usize;
    while target_end < bytes.len() && !matches!(bytes[target_end], b'|' | b'#' | b']') {
        target_end += 1;
    }
    if target_end == 0 {
        return None;
    }
    let target = &inner[..target_end];
    let mut rest = &inner[target_end..];
    let mut suffix = "";
    if let Some(after) = rest.strip_prefix('#') {
        let anchor_end = after
            .char_indices()
            .take_while(|(_, c)| *c != '|' && *c != ']')
            .map(|(idx, c)| idx + c.len_utf8())
            .last()?;
        if anchor_end == 0 {
            return None;
        }
        suffix = &rest[..anchor_end + 1];
        rest = &after[anchor_end..];
    }
    let display = if let Some(after) = rest.strip_prefix('|') {
        if after.is_empty() || after.contains(']') {
            return None;
        }
        Some(after.to_string())
    } else if !rest.is_empty() {
        return None;
    } else {
        None
    };
    Some((target, suffix, display))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_md_links_become_wikilinks() {
        assert_eq!(
            convert_alias_links("[My Alias]([[Reference Page]])"),
            "[[Reference Page|My Alias]]"
        );
        assert_eq!(convert_alias_links("[A]([[T|old]])"), "[[T|A]]");
    }

    #[test]
    fn wiki_tags_flatten() {
        let mut drops = HashSet::new();
        drops.insert("card".to_string());
        assert_eq!(
            convert_tags("#[[multi word tag]]", &drops),
            "#multi-word-tag"
        );
        assert_eq!(convert_tags("start #[[one]]", &drops), "start #one");
        assert_eq!(convert_tags("#card", &drops), "");
        assert_eq!(convert_tags("keep #card", &drops), "keep ");
        assert_eq!(convert_tags("#kept", &drops), "#kept");
        // A word-internal `#` is not a tag.
        assert_eq!(convert_tags("a#b", &drops), "a#b");
    }

    #[test]
    fn alias_references_retarget() {
        let mut map = HashMap::new();
        map.insert("mp".to_string(), "Logseq/Main Page".to_string());
        let index = LinkIndex { alias_map: &map };
        assert_eq!(
            rewrite_alias_references("see [[MP]] and [[MP|named]]", &index),
            "see [[Logseq/Main Page|MP]] and [[Logseq/Main Page|named]]"
        );
        // Block refs stay.
        assert_eq!(
            rewrite_alias_references("[[Page#^abc]]", &index),
            "[[Page#^abc]]"
        );
        assert_eq!(
            rewrite_alias_references("[[MP#top]] [[MP#^abc|x]]", &index),
            "[[MP#top]] [[MP#^abc|x]]"
        );
        // A `title::` or alias may hold a `#` itself.
        let map = HashMap::from([("issue #12".to_string(), "Logseq/i12".to_string())]);
        assert_eq!(
            rewrite_alias_references("[[Issue #12]]", &LinkIndex { alias_map: &map }),
            "[[Logseq/i12|Issue #12]]"
        );
    }

    #[test]
    fn planned_links_rewrite() {
        let mut pages = HashMap::new();
        pages.insert(
            "main page".to_string(),
            PlannedPageLink {
                target: "Logseq/Main Page".to_string(),
                display: None,
            },
        );
        pages.insert(
            "2024-06-15".to_string(),
            PlannedPageLink {
                target: "Logseq/Journals/2024-06-15".to_string(),
                display: Some("15 Jun 2024".to_string()),
            },
        );
        let out = rewrite_planned_page_links(
            "see [[Main Page]], [[Main Page#top]], [[2024-06-15]], ![[Main Page]], [[other]]",
            &pages,
            FilenameFormat::TripleLowbar,
        );
        assert_eq!(
            out,
            "see [[Logseq/Main Page]], [[Logseq/Main Page#top]], [[Logseq/Journals/2024-06-15|15 Jun 2024]], ![[Logseq/Main Page]], [[other]]"
        );
    }

    #[test]
    fn planned_links_to_names_with_a_hash_rewrite() {
        let mut pages = HashMap::new();
        for (name, target) in [("issue #12", "Logseq/Issue 12"), ("c#", "Logseq/C")] {
            pages.insert(
                name.to_string(),
                PlannedPageLink {
                    target: target.to_string(),
                    display: Some(if name == "c#" { "C#" } else { "Issue #12" }.to_string()),
                },
            );
        }
        pages.insert(
            "issue".to_string(),
            PlannedPageLink {
                target: "Logseq/Issue".to_string(),
                display: None,
            },
        );
        assert_eq!(
            rewrite_planned_page_links(
                "[[Issue #12]] [[Issue #12|bug]] [[C#]] [[Issue#^abc|x]] [[Issue#top]]",
                &pages,
                FilenameFormat::TripleLowbar,
            ),
            "[[Logseq/Issue 12|Issue #12]] [[Logseq/Issue 12|bug]] [[Logseq/C|C#]] [[Logseq/Issue#^abc|x]] [[Logseq/Issue#top]]"
        );
    }
}
