//! Obsidian task-status and inline-tag passes over pulldown-cmark's events.
//!
//! pulldown-cmark only knows `[ ]` / `[x]` tasks and has no `#tag` syntax.
//! Obsidian treats any single character in the brackets as a task status
//! (`[-]` cancelled, `[/]` in progress, ...) and marks the item up as
//! `li.task-list-item[data-task]`, which community themes style per status.
//! Same contract as `inline.rs`: user text stays in escaping `Text` events,
//! only fixed markup (plus one escaped status character) is emitted as HTML.

use super::scanner::{is_tag_boundary, tag_name_len};
use pulldown_cmark::{CowStr, Event, Tag, TagEnd};

// ── Tasks ───────────────────────────────────────────────────────────────

/// Parse a custom `[c]` status marker at the start of an item's first text.
/// Returns (status char, rest of the text). `c` is any single non-control
/// character other than `]`; it must be followed by whitespace, or end the
/// item (`end_follows`). Plain `[ ]` / `[x]` never get here: pulldown-cmark
/// already turned them into `TaskListMarker`.
fn parse_task_marker(t: &str, end_follows: bool) -> Option<(char, &str)> {
    let rest = t.strip_prefix('[')?;
    let mut chars = rest.chars();
    let c = chars.next()?;
    if c == ']' || c.is_control() || (c.is_whitespace() && c != ' ') {
        return None;
    }
    let after = chars.as_str().strip_prefix(']')?;
    match after.chars().next() {
        Some(w) if w.is_whitespace() => Some((c, after.trim_start())),
        None if end_follows => Some((c, after)),
        _ => None,
    }
}

/// Escape one status character for a double-quoted attribute value.
fn attr_char(c: char) -> String {
    match c {
        '"' => "&quot;".into(),
        '&' => "&amp;".into(),
        '<' => "&lt;".into(),
        '>' => "&gt;".into(),
        '\'' => "&#39;".into(),
        ' ' => String::new(),
        _ => c.to_string(),
    }
}

/// Rewrite every task item (standard or custom status) into Obsidian's
/// markup: `<li class="task-list-item[ is-checked]" data-task="c">` with a
/// checkbox carrying the same `data-task`. A space status is unchecked.
pub(super) fn tasks(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    let mut out = Vec::with_capacity(events.len());
    let mut it = events.into_iter().peekable();
    while let Some(ev) = it.next() {
        if !matches!(ev, Event::Start(Tag::Item)) {
            out.push(ev);
            continue;
        }
        // Loose lists put the marker inside a paragraph.
        let para =
            matches!(it.peek(), Some(Event::Start(Tag::Paragraph))).then(|| it.next().unwrap());
        let status = match it.peek() {
            Some(Event::TaskListMarker(checked)) => {
                let c = if *checked { 'x' } else { ' ' };
                it.next();
                Some((c, None))
            }
            Some(Event::Text(t)) => {
                // Peek past the text: is it the whole item (`- [-]`)?
                let t = t.clone();
                it.next();
                let end_follows = matches!(
                    it.peek(),
                    None | Some(Event::End(TagEnd::Item | TagEnd::Paragraph))
                );
                match parse_task_marker(&t, end_follows) {
                    Some((c, rest)) => Some((c, Some(rest.to_string()))),
                    None => {
                        // Not a task: put everything back as it was.
                        out.push(Event::Start(Tag::Item));
                        out.extend(para);
                        out.push(Event::Text(t));
                        continue;
                    }
                }
            }
            _ => None,
        };
        let Some((c, rest)) = status else {
            out.push(Event::Start(Tag::Item));
            out.extend(para);
            continue;
        };
        let checked = c != ' ';
        let task = attr_char(c);
        let (li_class, input_checked) = if checked {
            ("task-list-item is-checked", " checked")
        } else {
            ("task-list-item", "")
        };
        out.push(Event::Html(CowStr::from(format!(
            "<li class=\"{li_class}\" data-task=\"{task}\">"
        ))));
        out.extend(para);
        // Trailing newline: the same whitespace pulldown-cmark writes after
        // its own checkbox, which the reading-view CSS margins absorb.
        out.push(Event::Html(CowStr::from(format!(
            "<input type=\"checkbox\" class=\"task-list-item-checkbox\" data-task=\"{task}\"{input_checked} disabled>\n"
        ))));
        if let Some(rest) = rest.filter(|r| !r.is_empty()) {
            out.push(Event::Text(CowStr::from(rest)));
        }
    }
    out
}

// ── Tags ────────────────────────────────────────────────────────────────

/// Split `#tag`s out of body text into `<a href="#tag" class="tag">` (the
/// markup Obsidian renders and themes style). Tag rules are the scanner's
/// (`jasper_core::scanner`), so a pill appears exactly where the metadata
/// index sees a tag. Skips code blocks and link/image text. The tag text
/// itself stays a `Text` event, so publish heading ids and excerpts keep it.
pub(super) fn tags(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    let mut out = Vec::with_capacity(events.len());
    // Nesting depth of code blocks / links / images: no tags inside.
    let mut skip = 0usize;
    for ev in events {
        match ev {
            Event::Start(Tag::CodeBlock(_) | Tag::Link { .. } | Tag::Image { .. }) => {
                skip += 1;
                out.push(ev);
            }
            Event::End(TagEnd::CodeBlock | TagEnd::Link | TagEnd::Image) => {
                skip = skip.saturating_sub(1);
                out.push(ev);
            }
            Event::Text(t) if skip == 0 && t.contains('#') => split_tags(&t, &mut out),
            other => out.push(other),
        }
    }
    out
}

fn split_tags<'a>(t: &str, out: &mut Vec<Event<'a>>) {
    let bytes = t.as_bytes();
    let mut plain_start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'#' || !is_tag_boundary(i.checked_sub(1).map(|p| bytes[p])) {
            i += 1;
            continue;
        }
        let Some(len) = tag_name_len(&t[i + 1..]) else {
            i += 1;
            continue;
        };
        // A bare URL's fragment (`https://x.y/#part`) is not a tag: the word
        // the `#` sits in contains a scheme separator.
        let word_start = t[..i]
            .rfind(char::is_whitespace)
            .map_or(0, |w| w + t[w..].chars().next().map_or(1, char::len_utf8));
        if t[word_start..i].contains("://") {
            i += 1;
            continue;
        }
        let end = i + 1 + len;
        if plain_start < i {
            out.push(Event::Text(CowStr::from(t[plain_start..i].to_string())));
        }
        let name = &t[i + 1..end];
        out.push(Event::Html(CowStr::from(format!(
            "<a href=\"#{name}\" class=\"tag\">"
        ))));
        out.push(Event::Text(CowStr::from(t[i..end].to_string())));
        out.push(Event::Html(CowStr::from("</a>")));
        plain_start = end;
        i = end;
    }
    if plain_start < bytes.len() {
        out.push(Event::Text(CowStr::from(t[plain_start..].to_string())));
    }
}

#[cfg(test)]
#[path = "tasks_tags_tests.rs"]
mod tests;
