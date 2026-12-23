//! Evernote-internal note links: preprocessing, registration, and the
//! post-import resolution pass.
//!
//! ENEX carries no note ids — a link between two notes is only the anchor
//! text plus an `evernote://` (or Evernote share) URL. Before conversion,
//! every note-link anchor is replaced with a stable token (or, when it
//! shows no title, with the literal URL kept as an autolink); after every
//! export has been planned, tokens resolve against the planned note names
//! and become wikilinks.

use crate::util;
use std::collections::HashMap;

/// The anchor-href shapes that name another note: the desktop app scheme,
/// and the two web share forms.
pub fn is_evernote_note_href(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    if lower.starts_with("evernote://") {
        return true;
    }
    (lower.starts_with("http://") || lower.starts_with("https://"))
        && (lower.contains("share.evernote.com/note/") || lower.contains("evernote.com/shard/"))
}

/// A note-link anchor found while preparing a note body.
#[derive(Debug, Clone)]
pub struct PreparedLink {
    /// The token planted into the XHTML body (letters, digits, dashes:
    /// nothing the markdown converter escapes or collapses).
    pub token: String,
    /// The original href.
    pub href: String,
    /// The link text, sanitized the same way note titles are, so it can be
    /// matched against planned notes.
    pub title: String,
}

/// An upper bound on registered links per note, so a hostile body cannot
/// grow the registry without limit.
const MAX_LINKS_PER_NOTE: usize = 5_000;

/// Rewrite every note-link anchor in `content`:
///
/// - an anchor with usable text becomes a token planted into the body;
/// - an anchor whose text is empty or itself a URL keeps the raw link as
///   `<href>` text (escaped, so the HTML parser treats it as content).
///
/// Non-note links pass through untouched.
pub fn prepare_content(content: &str) -> (String, Vec<PreparedLink>) {
    let bytes = content.as_bytes();
    let mut out = String::with_capacity(content.len());
    let mut prepared: Vec<PreparedLink> = Vec::new();
    let mut cursor = 0usize;

    let mut index = 0usize;
    while index + 1 < bytes.len() {
        if bytes[index] != b'<' || bytes[index + 1] != b'a' {
            index += 1;
            continue;
        }
        // `<a` must open a tag: whitespace or `>` follows.
        let after = bytes.get(index + 2);
        if !matches!(
            after,
            Some(b' ') | Some(b'\t') | Some(b'\n') | Some(b'\r') | Some(b'>')
        ) {
            index += 1;
            continue;
        }

        let Some((attrs_start, attrs_end, tag_end)) = scan_tag(content, index) else {
            // An unterminated tag runs to the end of the body (as an HTML
            // parser reads it), so no later anchor can open. Rescanning
            // from every later `<a` made such input quadratic.
            break;
        };
        let attrs = &content[attrs_start..attrs_end];
        let href = tag_attr(attrs, "href").unwrap_or_default();
        if !is_evernote_note_href(&href) {
            index = tag_end;
            continue;
        }

        // Find the matching close tag (anchors do not nest in exports).
        let body_start = tag_end;
        let close = find_close_anchor(content, body_start);
        let body_end = close.unwrap_or(content.len());
        let inner = &content[body_start..body_end];
        let text = anchor_text(inner).trim().to_string();

        out.push_str(&content[cursor..index]);
        if text.is_empty() || is_evernote_note_href(&text) {
            // No usable title: preserve the link as an autolink.
            out.push_str("&lt;");
            out.push_str(&xml::escape(&href));
            out.push_str("&gt;");
        } else if prepared.len() < MAX_LINKS_PER_NOTE {
            let token = format!("ENEX-NOTE-LINK-{}-END", prepared.len());
            prepared.push(PreparedLink {
                token: token.clone(),
                href: href.clone(),
                title: util::sanitize_file_name(&text, ""),
            });
            out.push_str(&token);
        } else {
            // Registry full: degrade to the autolink form.
            out.push_str("&lt;");
            out.push_str(&xml::escape(&href));
            out.push_str("&gt;");
        }
        // Skip past the anchor; a missing close tag ends the body scan.
        let resume = close
            .map(|at| find_tag_end(content, at))
            .unwrap_or(content.len());
        cursor = resume.max(index + 1);
        index = cursor;
    }
    out.push_str(&content[cursor.min(content.len())..]);
    (out, prepared)
}

/// Whether an href is a plain http(s) link (safe on any input).
fn is_http_link(href: &str) -> bool {
    let lower = href.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Scan a tag's attribute section from `<a`, returning the attribute span
/// and the offset just past the tag's `>`.
fn scan_tag(content: &str, start: usize) -> Option<(usize, usize, usize)> {
    let bytes = content.as_bytes();
    let mut i = start + 2; // past "<a"
    let attrs_start = i;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some((attrs_start, i, i + 1));
                }
            }
        }
        i += 1;
    }
    None
}

/// Offset just past the `>` of the tag starting at `start`.
fn find_tag_end(content: &str, start: usize) -> usize {
    scan_tag(content, start)
        .map(|(_, _, end)| end)
        .unwrap_or(content.len())
}

/// Find `</a` (case-insensitive) at or after `start`; returns the offset
/// of the `<`.
fn find_close_anchor(content: &str, start: usize) -> Option<usize> {
    let bytes = content.as_bytes();
    let mut i = start;
    while i + 3 < bytes.len() {
        if bytes[i] == b'<'
            && bytes[i + 1] == b'/'
            && (bytes[i + 2] | 0x20) == b'a'
            && matches!(bytes[i + 3], b'>' | b' ' | b'\t' | b'\n' | b'\r')
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The visible text of an anchor body: tags stripped, entities decoded.
fn anchor_text(inner: &str) -> String {
    let mut text = String::with_capacity(inner.len());
    let bytes = inner.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            match scan_tag(
                inner,
                if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                    i + 1
                } else {
                    i
                },
            )
            .map(|(_, _, end)| end)
            {
                Some(end) if end > i => {
                    i = end;
                    continue;
                }
                _ => {
                    // A stray `<` with no tag end: the rest is kept
                    // literally. Retrying the scan at every later `<` was
                    // quadratic on a run of stray brackets.
                    text.push_str(&inner[i..]);
                    break;
                }
            }
        }
        let ch = inner[i..].chars().next().unwrap_or('\u{fffd}');
        text.push(ch);
        i += ch.len_utf8();
    }
    xml::decode_entities(&text)
}

/// Read one attribute value out of a tag's attribute text (already
/// entity-decoded by the scan, or not — decode defensively here).
fn tag_attr(attrs: &str, name: &str) -> Option<String> {
    let bytes = attrs.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Attribute name.
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        if i == start && bytes.get(i) == Some(&b'>') {
            break;
        }
        let attr_name = attrs[start..i].to_ascii_lowercase();
        // Optional `= value`.
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut value = String::new();
        if j < bytes.len() && bytes[j] == b'=' {
            j += 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let quote = bytes[j];
                let body = &attrs[j + 1..];
                let end = body.find(quote as char)?;
                value = body[..end].to_string();
                i = j + 1 + end + 1;
            } else {
                let vs = j;
                while j < bytes.len() && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                    j += 1;
                }
                value = attrs[vs..j].to_string();
                i = j;
            }
        } else {
            i = j;
        }
        if attr_name == name {
            return Some(xml::decode_entities(&value));
        }
    }
    None
}

/// Resolve one registered link to its final markdown text. Returns the
/// replacement plus whether the link failed to find its note.
pub fn resolve_link(
    link: &PreparedLink,
    from: &str,
    planned: &HashMap<String, Option<String>>,
    notebook_name: &str,
) -> (String, bool) {
    let target = planned.get(&link.title).cloned().flatten();
    match target {
        Some(path) => {
            let to = link_to_note(&path, from);
            let text = if to == link.title {
                format!("[[{to}]]")
            } else {
                format!("[[{to}|{}]]", link.title)
            };
            (text, false)
        }
        None => {
            // A share link naming a note this export does not hold stays
            // an external link; a desktop link wikilinks the title as
            // written (both count as unresolved).
            let text = if is_http_link(&link.href) {
                format!("[{}]({})", link.title, link.href)
            } else {
                let to = if !notebook_name.is_empty() && !from.ends_with(notebook_name) {
                    format!("{notebook_name}/{}", link.title)
                } else {
                    link.title.clone()
                };
                if to == link.title {
                    format!("[[{}]]", link.title)
                } else {
                    format!("[[{to}|{}]]", link.title)
                }
            };
            (text, true)
        }
    }
}

/// The wikilink text for a planned note path seen from `from`: the bare
/// name within the same folder, else `<folder name>/<name>`.
fn link_to_note(path: &str, from: &str) -> String {
    let base = path.strip_suffix(".md").unwrap_or(path);
    let parent = crate::vault::parent_of(base).unwrap_or_default();
    let name: String = crate::vault::base_name(base)
        .chars()
        .filter(|c| !matches!(c, '[' | ']' | '#' | '^' | '|'))
        .collect();
    if parent == from {
        name
    } else {
        let folder = crate::vault::base_name(&parent);
        format!("{folder}/{name}")
    }
}

/// Byte ranges of the table rows of a converted body, code fences left
/// out, in order. Rows the converter writes always start with a pipe, after
/// the `>` or `-` of a quote or list around the table.
fn table_rows(markdown: &str) -> Vec<(usize, usize)> {
    let mut rows = Vec::new();
    // Fence character and length while inside one.
    let mut fence: Option<(char, usize)> = None;
    let mut start = 0usize;
    for line in markdown.split_inclusive('\n') {
        let end = start + line.len();
        let text = line.trim_start_matches([' ', '\t', '>', '-']).trim_end();
        let marker = text.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = marker.map_or(0, |m| text.chars().take_while(|&c| c == m).count());
        match (fence, marker) {
            (Some((open, len)), Some(m)) if m == open && run >= len && run == text.len() => {
                fence = None;
            }
            (Some(_), _) => {}
            // Backticks further on make it inline code, not a fence.
            (None, Some(m)) if run >= 3 && !(m == '`' && text[run..].contains('`')) => {
                fence = Some((m, run));
            }
            (None, _) if text.starts_with('|') => rows.push((start, end)),
            _ => {}
        }
        start = end;
    }
    rows
}

/// Replace every prepared token in a note body with its resolved text,
/// counting the links that found no note.
pub fn apply_links(
    markdown: &str,
    links: &[PreparedLink],
    from: &str,
    planned: &HashMap<String, Option<String>>,
    notebook_name: &str,
) -> (String, usize) {
    if links.is_empty() {
        return (markdown.to_string(), 0);
    }
    // One pass over the body: a full-body `replace` per link was
    // O(links x body). Resolved text is never rescanned for tokens.
    let by_token: HashMap<&str, usize> = links
        .iter()
        .enumerate()
        .map(|(i, link)| (link.token.as_str(), i))
        .collect();
    let mut resolved: Vec<Option<String>> = vec![None; links.len()];
    let mut used: Vec<bool> = vec![false; links.len()];
    let rows = table_rows(markdown);
    let mut row = 0usize;
    let mut body = String::with_capacity(markdown.len());
    let mut unresolved = 0usize;
    let mut cursor = 0usize;
    let mut search = 0usize;
    while let Some(at) = markdown[search..].find(TOKEN_PREFIX).map(|at| at + search) {
        let after = at + TOKEN_PREFIX.len();
        let digits = markdown[after..]
            .bytes()
            .take_while(u8::is_ascii_digit)
            .count();
        let end = after + digits + TOKEN_SUFFIX.len();
        let index = markdown
            .get(at..end)
            .filter(|token| token.ends_with(TOKEN_SUFFIX))
            .and_then(|token| by_token.get(token).copied());
        let Some(index) = index else {
            search = after;
            continue;
        };
        if used[index] {
            search = after;
            continue;
        }
        used[index] = true;
        if resolved[index].is_none() {
            let (text, missed) = resolve_link(&links[index], from, planned, notebook_name);
            if missed {
                unresolved += 1;
            }
            resolved[index] = Some(text);
        }
        body.push_str(&markdown[cursor..at]);
        let text = resolved[index].as_deref().unwrap_or_default();
        while rows.get(row).is_some_and(|&(_, row_end)| row_end <= at) {
            row += 1;
        }
        if rows.get(row).is_some_and(|&(row_start, _)| row_start <= at) {
            // A bare pipe would end the cell inside the link.
            body.push_str(&text.replace('|', "\\|"));
        } else {
            body.push_str(text);
        }
        cursor = end;
        search = end;
    }
    body.push_str(&markdown[cursor..]);
    (body, unresolved)
}

/// Token shape planted by [`prepare_content`]: prefix, link index, suffix.
const TOKEN_PREFIX: &str = "ENEX-NOTE-LINK-";
const TOKEN_SUFFIX: &str = "-END";

/// Minimal XML-escaping helpers for text planted into XHTML content.
mod xml {
    pub fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    }

    pub fn decode_entities(raw: &str) -> String {
        crate::formats::evernote_enex::xml::decode_entities(raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evernote_note_hrefs_are_detected() {
        assert!(is_evernote_note_href(
            "evernote:///view/1000/s1/1111-2222/1111-2222/"
        ));
        assert!(is_evernote_note_href("evernote://view/123/abc"));
        assert!(is_evernote_note_href(
            "https://share.evernote.com/note/1111-2222"
        ));
        assert!(is_evernote_note_href(
            "https://www.evernote.com/shard/s51/nl/1234/2222/"
        ));
        assert!(!is_evernote_note_href(
            "https://www.evernote.com/client/web"
        ));
        assert!(!is_evernote_note_href("https://example.test/"));
        assert!(!is_evernote_note_href("Re: budget"));
    }

    #[test]
    fn titled_anchors_become_tokens_and_register() {
        let content = r#"<div>See <a style="color: green;" href="evernote:///view/1/s/A/B/">Other note</a>.</div>"#;
        let (prepared_content, links) = prepare_content(content);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].href, "evernote:///view/1/s/A/B/");
        assert_eq!(links[0].title, "Other note");
        assert!(prepared_content.contains("ENEX-NOTE-LINK-0-END"));
        assert!(!prepared_content.contains("evernote:///"));
        assert!(prepared_content.starts_with("<div>See "));
        assert!(prepared_content.ends_with(".</div>"));
    }

    #[test]
    fn an_anchor_without_usable_text_keeps_the_raw_link() {
        let href = "evernote:///view/1000/s1/2222/2222/";
        let content = format!(r#"<div>Shown as its own URL: <a href="{href}">{href}</a></div>"#);
        let (prepared, links) = prepare_content(&content);
        assert!(links.is_empty());
        assert!(prepared.contains("&lt;evernote:///view/1000/s1/2222/2222/&gt;"));
    }

    #[test]
    fn non_note_anchors_pass_through() {
        let content = r#"<a href="https://example.test/">site</a><a href="local.html">x</a>"#;
        let (prepared, links) = prepare_content(content);
        assert_eq!(prepared, content);
        assert!(links.is_empty());
    }

    #[test]
    fn entity_encoded_anchors_decode() {
        let content = "<a href=\"evernote:///view/1/s/A/B/\">Q3 &amp; plans</a>";
        let (_, links) = prepare_content(content);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].title, "Q3 & plans");
    }

    #[test]
    fn resolution_in_the_same_folder_is_the_bare_name() {
        let mut planned = HashMap::new();
        planned.insert(
            "Other note".to_string(),
            Some("Evernote/nb/Other note.md".to_string()),
        );
        let link = PreparedLink {
            token: "T0".into(),
            href: "evernote:///x".into(),
            title: "Other note".into(),
        };
        let (text, unresolved) = resolve_link(&link, "Evernote/nb", &planned, "nb");
        assert_eq!(text, "[[Other note]]");
        assert!(!unresolved);
    }

    #[test]
    fn resolution_across_notebooks_names_the_folder() {
        let mut planned = HashMap::new();
        planned.insert(
            "Shared Note".to_string(),
            Some("Evernote/nb-b/Shared Note.md".to_string()),
        );
        let link = PreparedLink {
            token: "T0".into(),
            href: "evernote:///x".into(),
            title: "Shared Note".into(),
        };
        let (text, unresolved) = resolve_link(&link, "Evernote/nb-a", &planned, "nb-a");
        assert_eq!(text, "[[nb-b/Shared Note|Shared Note]]");
        assert!(!unresolved);
    }

    #[test]
    fn an_unresolved_desktop_link_wikilinks_the_title() {
        let planned = HashMap::new();
        let link = PreparedLink {
            token: "T0".into(),
            href: "evernote:///view/0/s/x/y/".into(),
            title: "Original title".into(),
        };
        let (text, unresolved) = resolve_link(&link, "Evernote/nb", &planned, "nb");
        assert_eq!(text, "[[Original title]]");
        assert!(unresolved);
    }

    #[test]
    fn an_unresolved_share_link_stays_an_external_link() {
        let planned = HashMap::new();
        let link = PreparedLink {
            token: "T0".into(),
            href: "https://share.evernote.com/note/3333".into(),
            title: "Someone else's note".into(),
        };
        let (text, unresolved) = resolve_link(&link, "Evernote/nb", &planned, "nb");
        assert_eq!(
            text,
            "[Someone else's note](https://share.evernote.com/note/3333)"
        );
        assert!(unresolved);
    }

    #[test]
    fn a_link_on_a_table_row_escapes_its_pipe() {
        let planned = HashMap::from([("Two".to_string(), Some("Evernote/nb2/Two.md".to_string()))]);
        let links: Vec<PreparedLink> = (0..5)
            .map(|n| PreparedLink {
                token: format!("ENEX-NOTE-LINK-{n}-END"),
                href: "evernote:///a".into(),
                title: "Two".into(),
            })
            .collect();
        let (body, _) = apply_links(
            "ENEX-NOTE-LINK-0-END\n\n| ENEX-NOTE-LINK-1-END | z |\n| --- | --- |\n\n\
             ```\n| ENEX-NOTE-LINK-2-END |\n```\nENEX-NOTE-LINK-3-END\n\n\
             ```a```\n\n> | ENEX-NOTE-LINK-4-END |\n> | --- |",
            &links,
            "Evernote/nb1",
            &planned,
            "nb1",
        );
        assert_eq!(
            body,
            "[[nb2/Two|Two]]\n\n| [[nb2/Two\\|Two]] | z |\n| --- | --- |\n\n\
             ```\n| [[nb2/Two|Two]] |\n```\n[[nb2/Two|Two]]\n\n\
             ```a```\n\n> | [[nb2/Two\\|Two]] |\n> | --- |"
        );
    }

    #[test]
    fn apply_links_replaces_tokens_and_counts_misses() {
        let mut planned = HashMap::new();
        planned.insert(
            "Found".to_string(),
            Some("Evernote/nb/Found.md".to_string()),
        );
        let links = vec![
            PreparedLink {
                token: "ENEX-NOTE-LINK-0-END".into(),
                href: "evernote:///a".into(),
                title: "Found".into(),
            },
            PreparedLink {
                token: "ENEX-NOTE-LINK-1-END".into(),
                href: "evernote:///b".into(),
                title: "Missing".into(),
            },
        ];
        let (body, unresolved) = apply_links(
            "see ENEX-NOTE-LINK-0-END and ENEX-NOTE-LINK-1-END",
            &links,
            "Evernote/nb",
            &planned,
            "nb",
        );
        assert_eq!(body, "see [[Found]] and [[Missing]]");
        assert_eq!(unresolved, 1);
    }
}
