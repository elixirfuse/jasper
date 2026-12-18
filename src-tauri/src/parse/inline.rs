//! Obsidian-syntax event transforms layered on pulldown-cmark's stream.
//!
//! pulldown-cmark has no `==highlight==`, no `> [!callout]`, and its footnote
//! HTML relies on bare `id`s (which ammonia strips) with no backrefs. These
//! passes rewrite the event stream before `push_html`, so code spans/blocks
//! (separate `Code`/`CodeBlock` events) are never touched and every
//! user-supplied string still flows through pulldown's escaping `Text` path.
//! Only fixed, sanitized markup is emitted as raw HTML.

use pulldown_cmark::utils::TextMergeStream;
use pulldown_cmark::{CowStr, Event, Tag, TagEnd};
use std::collections::HashMap;

/// Prefix ammonia adds to every allowed `id` (see `render.rs` `id_prefix`).
/// Footnote hrefs are emitted pre-prefixed so they match the sanitized ids.
pub(super) const ID_PREFIX: &str = "user-content-";

/// Run all Obsidian-syntax passes over a parser's event stream.
pub(super) fn transform<'a>(events: impl Iterator<Item = Event<'a>>) -> Vec<Event<'a>> {
    // Merged text: `[!note]` and `==x==` can otherwise arrive split across
    // several `Text` events (pulldown splits at `[`, `!`, entity refs).
    let merged: Vec<Event<'a>> = TextMergeStream::new(events).collect();
    // Tasks before highlights (they read an item's first text event whole);
    // tags last, after every pass that splits or rewrites `Text`.
    super::tasks_tags::tags(footnotes(highlights(super::tasks_tags::tasks(callouts(
        merged,
    )))))
}

// ── Callouts ────────────────────────────────────────────────────────────

/// Parse a `[!type]` / `[!type]-` / `[!type]+` marker at the start of `t`.
/// Returns (lowercased type, fold char, byte length of the marker).
fn parse_callout_marker(t: &str) -> Option<(String, Option<char>, usize)> {
    let rest = t.strip_prefix("[!")?;
    let close = rest.find(']')?;
    let raw = &rest[..close];
    // Type is a CSS hook (`data-callout`), so restrict it to a safe charset
    // instead of escaping: anything else is not treated as a callout.
    if raw.is_empty()
        || raw.len() > 64
        || !raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return None;
    }
    let mut len = 2 + close + 1;
    let fold = match t[len..].chars().next() {
        Some(c @ ('+' | '-')) => {
            len += 1;
            Some(c)
        }
        _ => None,
    };
    Some((raw.to_ascii_lowercase(), fold, len))
}

/// Default title when none is given: the type, first letter uppercased.
fn default_title(kind: &str) -> String {
    let mut c = kind.chars();
    match c.next() {
        Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
        None => String::new(),
    }
}

/// Rewrite `> [!type] Title` blockquotes into Obsidian callout markup:
/// `div.callout[data-callout] > div.callout-title + div.callout-content`.
/// Title and content carry `dir="auto"` so RTL text lays out correctly.
fn callouts(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    let mut out = Vec::with_capacity(events.len() + 8);
    // One entry per open blockquote: true when it became a callout.
    let mut stack: Vec<bool> = Vec::new();
    let mut it = events.into_iter().peekable();
    while let Some(ev) = it.next() {
        match ev {
            Event::Start(Tag::BlockQuote(kind)) => {
                // Need `Start(Paragraph)` then a `Text` starting with `[!`.
                let mut look: Vec<Event<'_>> = Vec::new();
                if matches!(it.peek(), Some(Event::Start(Tag::Paragraph))) {
                    look.push(it.next().unwrap());
                    if matches!(it.peek(), Some(Event::Text(t)) if t.starts_with("[!")) {
                        look.push(it.next().unwrap());
                    }
                }
                let marker = match look.get(1) {
                    Some(Event::Text(t)) => parse_callout_marker(t).map(|m| (m, t.clone())),
                    _ => None,
                };
                let Some(((kind_s, fold, mlen), text)) = marker else {
                    stack.push(false);
                    out.push(Event::Start(Tag::BlockQuote(kind)));
                    out.extend(look);
                    continue;
                };
                stack.push(true);
                let fold_attr = match fold {
                    Some(c) => format!(" data-callout-fold=\"{c}\""),
                    None => String::new(),
                };
                // Obsidian's fold-state classes, set here so a folded callout
                // is collapsed from first paint (the toggle is frontend JS).
                let fold_class = match fold {
                    Some('-') => " is-collapsible is-collapsed",
                    Some(_) => " is-collapsible",
                    None => "",
                };
                out.push(Event::Html(CowStr::from(format!(
                    "<div class=\"callout{fold_class}\" data-callout=\"{kind_s}\"{fold_attr}>\n\
                     <div class=\"callout-title\" dir=\"auto\"><div class=\"callout-title-inner\">"
                ))));
                // Title = rest of the first line (inline events included).
                let mut title: Vec<Event<'_>> = Vec::new();
                let rest = text[mlen..].trim_start();
                if !rest.is_empty() {
                    title.push(Event::Text(CowStr::from(rest.to_string())));
                }
                let mut para_continues = false;
                while let Some(next) = it.peek() {
                    match next {
                        Event::End(TagEnd::Paragraph) => {
                            it.next();
                            break;
                        }
                        Event::SoftBreak | Event::HardBreak => {
                            it.next();
                            para_continues = true;
                            break;
                        }
                        _ => title.push(it.next().unwrap()),
                    }
                }
                if title.is_empty() {
                    title.push(Event::Text(CowStr::from(default_title(&kind_s))));
                }
                out.extend(title);
                out.push(Event::Html(CowStr::from(
                    "</div></div>\n<div class=\"callout-content\" dir=\"auto\">\n",
                )));
                if para_continues {
                    out.push(Event::Start(Tag::Paragraph));
                }
            }
            Event::End(TagEnd::BlockQuote(kind)) => {
                if stack.pop().unwrap_or(false) {
                    out.push(Event::Html(CowStr::from("</div></div>\n")));
                } else {
                    out.push(Event::End(TagEnd::BlockQuote(kind)));
                }
            }
            other => out.push(other),
        }
    }
    out
}

// ── Highlights ──────────────────────────────────────────────────────────

/// Obsidian color-highlight emoji → CSS class suffix (`mark.hl-<name>`).
const HL_COLORS: [(char, &str); 6] = [
    ('\u{1F534}', "red"),
    ('\u{1F7E0}', "orange"),
    ('\u{1F7E1}', "yellow"),
    ('\u{1F7E2}', "green"),
    ('\u{1F535}', "blue"),
    ('\u{1F7E3}', "purple"),
];

#[derive(Clone, Copy)]
struct Delim {
    ev: usize,
    off: usize,
    depth: usize,
    can_open: bool,
    can_close: bool,
}

enum Mark {
    Open {
        color: Option<&'static str>,
        strip: usize,
    },
    Close,
}

fn is_inline_tag(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. }
    )
}

fn is_inline_end(tag: &TagEnd) -> bool {
    matches!(
        tag,
        TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link
    )
}

/// Whether the event adjacent to a delimiter sitting at a text boundary
/// counts as "content" (non-whitespace) for flanking purposes.
fn is_inline_neighbor(ev: Option<&Event<'_>>) -> bool {
    match ev {
        Some(Event::Start(t)) => is_inline_tag(t),
        Some(Event::End(t)) => is_inline_end(t),
        Some(
            Event::Text(_)
            | Event::Code(_)
            | Event::InlineMath(_)
            | Event::InlineHtml(_)
            | Event::FootnoteReference(_),
        ) => true,
        _ => false,
    }
}

/// Leading color emoji (plus an optional VS16 and one space) after an opener.
fn color_prefix(s: &str) -> (Option<&'static str>, usize) {
    let mut chars = s.char_indices();
    let Some((_, c)) = chars.next() else {
        return (None, 0);
    };
    let Some(&(_, name)) = HL_COLORS.iter().find(|(e, _)| *e == c) else {
        return (None, 0);
    };
    let mut len = c.len_utf8();
    if s[len..].starts_with('\u{FE0F}') {
        len += '\u{FE0F}'.len_utf8();
    }
    if s[len..].starts_with(' ') {
        len += 1;
    }
    (Some(name), len)
}

/// Rewrite `==text==` / `==🔴 text==` into `<mark>` / `<mark class="hl-red">`.
/// Delimiters pair only within one block and at the same inline-tag depth,
/// so markup can never be emitted mis-nested; `===` runs are left alone.
fn highlights(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    let mut delims: Vec<Delim> = Vec::new();
    let mut depth = 0usize;
    let mut skip = 0usize; // inside code block / image alt text
    for (i, ev) in events.iter().enumerate() {
        match ev {
            Event::Start(Tag::CodeBlock(_) | Tag::Image { .. }) => skip += 1,
            Event::End(TagEnd::CodeBlock | TagEnd::Image) => skip = skip.saturating_sub(1),
            Event::Start(t) if is_inline_tag(t) => depth += 1,
            Event::End(t) if is_inline_end(t) => depth = depth.saturating_sub(1),
            Event::Text(t) if skip == 0 => {
                let b = t.as_bytes();
                let mut p = 0;
                while p + 1 < b.len() {
                    if b[p] != b'=' {
                        p += 1;
                        continue;
                    }
                    let mut q = p;
                    while q < b.len() && b[q] == b'=' {
                        q += 1;
                    }
                    if q - p == 2 {
                        let before = t[..p].chars().next_back();
                        let after = t[q..].chars().next();
                        let before_ok = match before {
                            Some(c) => !c.is_whitespace(),
                            None => is_inline_neighbor(i.checked_sub(1).map(|j| &events[j])),
                        };
                        let after_ok = match after {
                            Some(c) => !c.is_whitespace(),
                            None => is_inline_neighbor(events.get(i + 1)),
                        };
                        delims.push(Delim {
                            ev: i,
                            off: p,
                            depth,
                            can_open: after_ok,
                            can_close: before_ok,
                        });
                    }
                    p = q;
                }
            }
            // Any other start/end is a block boundary: drop pending openers.
            Event::Start(_) | Event::End(_) => delims.push(Delim {
                ev: usize::MAX,
                off: 0,
                depth: 0,
                can_open: false,
                can_close: false,
            }),
            _ => {}
        }
    }

    // Pair delimiters. `usize::MAX` entries are block-boundary resets.
    let mut marks: HashMap<usize, Vec<(usize, Mark)>> = HashMap::new();
    let mut open: Option<Delim> = None;
    for d in delims {
        if d.ev == usize::MAX {
            open = None;
            continue;
        }
        if let Some(o) = open {
            if d.depth < o.depth {
                open = None;
            } else if d.can_close && d.depth == o.depth {
                let text = match &events[o.ev] {
                    Event::Text(t) => t,
                    _ => unreachable!("delims only come from Text events"),
                };
                let (color, strip) = color_prefix(&text[o.off + 2..]);
                // `==🔴==` (emoji only) would leave an empty mark: still fine.
                marks
                    .entry(o.ev)
                    .or_default()
                    .push((o.off, Mark::Open { color, strip }));
                marks.entry(d.ev).or_default().push((d.off, Mark::Close));
                open = None;
                continue;
            }
        }
        if d.can_open {
            open = Some(d);
        }
    }
    if marks.is_empty() {
        return events;
    }

    let mut out = Vec::with_capacity(events.len() + marks.len() * 4);
    for (i, ev) in events.into_iter().enumerate() {
        let Some(mut ms) = marks.remove(&i) else {
            out.push(ev);
            continue;
        };
        let Event::Text(t) = ev else { unreachable!() };
        ms.sort_by_key(|(off, _)| *off);
        let mut pos = 0;
        for (off, m) in ms {
            if off > pos {
                out.push(Event::Text(CowStr::from(t[pos..off].to_string())));
            }
            match m {
                Mark::Open { color, strip } => {
                    let tag = match color {
                        Some(c) => format!("<mark class=\"hl-{c}\">"),
                        None => "<mark>".to_string(),
                    };
                    out.push(Event::InlineHtml(CowStr::from(tag)));
                    pos = off + 2 + strip;
                }
                Mark::Close => {
                    out.push(Event::InlineHtml(CowStr::from("</mark>")));
                    pos = off + 2;
                }
            }
        }
        if pos < t.len() {
            out.push(Event::Text(CowStr::from(t[pos..].to_string())));
        }
    }
    out
}

// ── Footnotes ───────────────────────────────────────────────────────────

/// Bracketless "pill" footnote refs with working anchors and backrefs.
/// Numbers are assigned by first appearance (ref or definition), matching
/// pulldown-cmark; ids are numeric so no user text reaches an attribute.
/// Definitions are moved after the last block, in number order, wherever
/// they were written: Obsidian's footnote section sits at the end of the note.
fn footnotes(events: Vec<Event<'_>>) -> Vec<Event<'_>> {
    let mut numbers: HashMap<String, usize> = HashMap::new();
    let mut ref_counts: HashMap<usize, usize> = HashMap::new();
    let mut number_of = |name: &str| {
        let next = numbers.len() + 1;
        *numbers.entry(name.to_string()).or_insert(next)
    };
    let mut out = Vec::with_capacity(events.len());
    // Each definition's events, collected whole; `open` is the one being read.
    let mut defs: Vec<(usize, Vec<Event<'_>>)> = Vec::new();
    let mut open = false;
    for ev in events {
        let ev = match ev {
            Event::FootnoteReference(name) => {
                let n = number_of(&name);
                let k = ref_counts.entry(n).or_insert(0);
                *k += 1;
                // Repeat refs get a suffixed id so ids stay unique; the
                // backref targets the first one.
                let id = if *k == 1 {
                    format!("fnref-{n}")
                } else {
                    format!("fnref-{n}-{k}")
                };
                Event::InlineHtml(CowStr::from(format!(
                    "<sup class=\"footnote-ref\" id=\"{id}\"><a href=\"#{ID_PREFIX}fn-{n}\" \
                     class=\"footnote-link\">{n}</a></sup>"
                )))
            }
            Event::Start(Tag::FootnoteDefinition(name)) => {
                let n = number_of(&name);
                open = true;
                defs.push((
                    n,
                    vec![Event::Html(CowStr::from(format!(
                        "<div class=\"footnote-definition\" id=\"fn-{n}\">\
                         <sup class=\"footnote-definition-label\">{n}</sup>"
                    )))],
                ));
                continue;
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                open = false;
                if let Some((n, body)) = defs.last_mut() {
                    body.push(Event::Html(CowStr::from(format!(
                        "<a href=\"#{ID_PREFIX}fnref-{n}\" class=\"footnote-backref\">\u{21A9}\u{FE0E}</a></div>\n"
                    ))));
                }
                continue;
            }
            other => other,
        };
        match defs.last_mut() {
            Some((_, body)) if open => body.push(ev),
            _ => out.push(ev),
        }
    }
    // Stable: two definitions of one name keep their source order.
    defs.sort_by_key(|(n, _)| *n);
    out.extend(defs.into_iter().flat_map(|(_, body)| body));
    out
}

#[cfg(test)]
#[path = "inline_tests.rs"]
mod tests;
