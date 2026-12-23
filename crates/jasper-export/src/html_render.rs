//! Markdown to HTML (and Evernote's ENML) for the exporters.

use crate::markdown::{heading_slug, percent_decode, percent_encode_href};
use pulldown_cmark::{CodeBlockKind, CowStr, Event, LinkType, Options, Parser, Tag, TagEnd};
use std::collections::{HashMap, HashSet, VecDeque};

pub(crate) fn markdown_options() -> Options {
    Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

/// What the rendered note is embedded in.
#[derive(Clone, Copy)]
pub enum HtmlDialect<'a> {
    /// An HTML page. `section` is the id of the element around the note when
    /// several notes share one page: it prefixes every id, so equal headings
    /// in two notes stay apart.
    Html { section: Option<&'a str> },
    /// ENML: no `input`, no `id` or `class`, and only absolute URLs.
    Enml,
}

/// What an exporter puts in place of a link or image target.
pub enum TargetOut {
    Url(String),
    /// No target: a link keeps its text, an image becomes its file name.
    Text,
    /// Ready markup in place of an image. A link treats it as [`Self::Text`].
    Html(String),
}

pub struct RenderedHtml {
    pub html: String,
    /// The ids given to headings.
    pub anchors: HashSet<String>,
}

fn has_scheme(url: &str) -> bool {
    url.find([':', '/', '?', '#'])
        .is_some_and(|i| url.as_bytes()[i] == b':')
}

/// Neutralize dangerous URL schemes (`javascript:`, `vbscript:`, `data:`, etc.)
/// while keeping safe protocols (`http`, `https`, `mailto`, `tel`) and relative/fragment URLs.
fn sanitize_html_url(url: &str, is_image: bool) -> Option<&'static str> {
    let trimmed: String = url
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect::<String>();
    let trimmed = trimmed.trim();
    if !has_scheme(trimmed) {
        return None;
    }
    let scheme = trimmed.split(':').next().unwrap_or("");
    if scheme.eq_ignore_ascii_case("http")
        || scheme.eq_ignore_ascii_case("https")
        || scheme.eq_ignore_ascii_case("mailto")
        || scheme.eq_ignore_ascii_case("tel")
    {
        return None;
    }
    Some(if is_image { "" } else { "#" })
}

fn url_file_name(url: &str) -> String {
    let path = url.split(['#', '?']).next().unwrap_or(url);
    percent_decode(path.rsplit('/').next().unwrap_or(path))
}

/// Whether `path` names an image a browser shows in an `<img>`.
pub(crate) fn is_image_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "ico" | "avif" | "tif" | "tiff"
    )
}

/// The text of `event` as a reader sees it, for heading ids and `alt`.
fn push_plain_text(out: &mut String, event: &Event) {
    match event {
        Event::Text(t) | Event::Code(t) | Event::InlineHtml(t) => out.push_str(t),
        Event::SoftBreak | Event::HardBreak => out.push(' '),
        _ => {}
    }
}

/// One id per heading, in order: the slug the link rewriter writes for it, with
/// a number added when an earlier heading already has it.
fn heading_ids(events: &[Event], prefix: &str) -> (VecDeque<Option<String>>, HashSet<String>) {
    let mut ids = VecDeque::new();
    let mut used = HashSet::new();
    let mut next_number: HashMap<String, usize> = HashMap::new();
    let mut current: Option<String> = None;
    for event in events {
        match event {
            Event::Start(Tag::Heading { .. }) => current = Some(String::new()),
            Event::End(TagEnd::Heading(_)) => {
                let slug = heading_slug(&current.take().unwrap_or_default());
                if slug.is_empty() {
                    ids.push_back(None);
                    continue;
                }
                let base = format!("{prefix}{slug}");
                let mut id = base.clone();
                let n = next_number.entry(base.clone()).or_insert(1);
                while !used.insert(id.clone()) {
                    id = format!("{base}-{n}");
                    *n += 1;
                }
                ids.push_back(Some(id));
            }
            other => {
                if let Some(text) = &mut current {
                    push_plain_text(text, other);
                }
            }
        }
    }
    (ids, used)
}

/// Render a Markdown body to an HTML fragment, escaping raw HTML blocks/inline
/// HTML and neutralizing dangerous URL schemes so untrusted vault content cannot
/// inject scripts into exported files. `map_target` sees every link (`false`)
/// and image (`true`) target after that check, except `#fragment` links.
pub fn render_note_html(
    markdown_body: &str,
    dialect: HtmlDialect,
    map_target: &mut dyn FnMut(String, bool) -> TargetOut,
) -> RenderedHtml {
    let events: Vec<Event> = Parser::new_ext(markdown_body, markdown_options()).collect();
    let (enml, section) = match dialect {
        HtmlDialect::Html { section } => (false, section),
        HtmlDialect::Enml => (true, None),
    };
    let prefix = section.map(|s| format!("{s}-")).unwrap_or_default();
    let (mut ids, anchors) = if enml {
        Default::default()
    } else {
        heading_ids(&events, &prefix)
    };

    let mut out: Vec<Event> = Vec::with_capacity(events.len());
    // One entry per open link: whether its tag was written.
    let mut open_links: Vec<bool> = Vec::new();
    let mut footnotes: HashMap<CowStr, usize> = HashMap::new();
    let mut footnote_number = |name: CowStr<'_>| {
        let next = footnotes.len() + 1;
        *footnotes.entry(name.into_static()).or_insert(next)
    };

    let mut events = events.into_iter();
    while let Some(event) = events.next() {
        match event {
            Event::Html(html) | Event::InlineHtml(html) => out.push(Event::Text(html)),
            Event::Start(Tag::Heading {
                level,
                classes,
                attrs,
                ..
            }) => out.push(Event::Start(Tag::Heading {
                level,
                id: ids.pop_front().flatten().map(CowStr::from),
                classes,
                attrs,
            })),
            Event::Start(Tag::Link {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let safe = sanitize_html_url(&dest_url, false)
                    .map(str::to_string)
                    .unwrap_or_else(|| dest_url.to_string());
                let url = if link_type == LinkType::Email {
                    Some(safe)
                } else if let (false, Some(fragment)) = (enml, safe.strip_prefix('#')) {
                    let anchor = format!("{prefix}{}", heading_slug(&percent_decode(fragment)));
                    Some(match section {
                        _ if fragment.is_empty() => safe,
                        _ if anchors.contains(&anchor) => {
                            format!("#{}", percent_encode_href(&anchor))
                        }
                        Some(section) => format!("#{section}"),
                        None => safe,
                    })
                } else {
                    match map_target(safe, false) {
                        TargetOut::Url(url) if !enml || has_scheme(&url) => Some(url),
                        _ => None,
                    }
                };
                open_links.push(url.is_some());
                if let Some(url) = url {
                    out.push(Event::Start(Tag::Link {
                        link_type,
                        dest_url: url.into(),
                        title,
                        id,
                    }));
                }
            }
            Event::End(TagEnd::Link) => {
                if open_links.pop() != Some(false) {
                    out.push(event);
                }
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                // The whole image is taken here: its content is only the alt text.
                let mut alt = String::new();
                let mut depth = 0usize;
                for inner in events.by_ref() {
                    match inner {
                        Event::Start(_) => depth += 1,
                        Event::End(_) if depth == 0 => break,
                        Event::End(_) => depth -= 1,
                        other => push_plain_text(&mut alt, &other),
                    }
                }
                let safe = sanitize_html_url(&dest_url, true)
                    .map(str::to_string)
                    .unwrap_or_else(|| dest_url.to_string());
                let name = url_file_name(&safe);
                let label = if name.is_empty() { alt.clone() } else { name };
                match map_target(safe, true) {
                    TargetOut::Html(html) => out.push(Event::InlineHtml(html.into())),
                    TargetOut::Url(url) if !enml || has_scheme(&url) => {
                        let path = url.split(['#', '?']).next().unwrap_or("");
                        let file = path.rsplit('/').next().unwrap_or(path);
                        let (start, text) =
                            if has_scheme(&url) || !file.contains('.') || is_image_path(path) {
                                let image = Tag::Image {
                                    link_type,
                                    dest_url: url.into(),
                                    title,
                                    id,
                                };
                                (Some(image), alt)
                            } else if open_links.last() == Some(&true) {
                                (None, label)
                            } else {
                                // A PDF, sound or video in an `<img>` is a broken picture.
                                let link = Tag::Link {
                                    link_type,
                                    dest_url: url.into(),
                                    title,
                                    id,
                                };
                                (Some(link), if alt.is_empty() { label } else { alt })
                            };
                        let end = start.as_ref().map(Tag::to_end);
                        out.extend(start.map(Event::Start));
                        out.push(Event::Text(text.into()));
                        out.extend(end.map(Event::End));
                    }
                    _ => out.push(Event::Text(label.into())),
                }
            }
            Event::FootnoteReference(name) if enml => {
                let n = footnote_number(name);
                out.push(Event::InlineHtml(format!("<sup>{n}</sup>").into()));
            }
            Event::Start(Tag::FootnoteDefinition(name)) if enml => {
                let n = footnote_number(name);
                out.push(Event::Html(format!("<div><sup>{n}</sup> ").into()));
            }
            Event::End(TagEnd::FootnoteDefinition) if enml => {
                out.push(Event::Html("</div>\n".into()));
            }
            Event::FootnoteReference(name) => {
                out.push(Event::FootnoteReference(
                    format!("{prefix}fn-{name}").into(),
                ));
            }
            Event::Start(Tag::FootnoteDefinition(name)) => {
                out.push(Event::Start(Tag::FootnoteDefinition(
                    format!("{prefix}fn-{name}").into(),
                )));
            }
            Event::TaskListMarker(done) if enml => {
                out.push(Event::InlineHtml(
                    format!("<en-todo checked=\"{done}\"/>").into(),
                ));
            }
            // The indented form is the one without a `language-*` class.
            Event::Start(Tag::CodeBlock(_)) if enml => {
                out.push(Event::Start(Tag::CodeBlock(CodeBlockKind::Indented)));
            }
            other => out.push(other),
        }
    }

    let mut html = String::with_capacity(markdown_body.len() + 64);
    pulldown_cmark::html::push_html(&mut html, out.into_iter());
    RenderedHtml { html, anchors }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(md: &str, dialect: HtmlDialect) -> String {
        render_note_html(md, dialect, &mut |url, _| TargetOut::Url(url)).html
    }
    const PAGE: HtmlDialect = HtmlDialect::Html { section: None };

    #[test]
    fn html_renderer_neutralizes_dangerous_url_schemes() {
        let md = "[xss](javascript:alert(1)) \
                  [vb](VbScRiPt:msgbox(1)) \
                  [data](data:text/html,<script>alert(1)</script>) \
                  ![img](javascript:alert(2)) \
                  [ok](https://example.com) \
                  [mail](mailto:hi@example.com) \
                  [anchor](#sec) \
                  ![local](__jasper_inline/pic.png)";
        let html = render(md, PAGE);
        assert!(!html.to_ascii_lowercase().contains("javascript:"));
        assert!(!html.to_ascii_lowercase().contains("vbscript:"));
        assert!(!html.to_ascii_lowercase().contains("data:text/html"));
        assert!(html.contains("href=\"https://example.com\""));
        assert!(html.contains("href=\"mailto:hi@example.com\""));
        assert!(html.contains("href=\"#sec\""));
        assert!(html.contains("src=\"__jasper_inline/pic.png\""));
        let enml = render(md, HtmlDialect::Enml).to_ascii_lowercase();
        assert!(!enml.contains("javascript:") && !enml.contains("vbscript:"));
    }

    #[test]
    fn headings_get_unique_ids_that_their_links_use() {
        let html = render(
            "# A **b** `c`\n\n## Same\n\n## Same\n\n[x](#A%20b%20c) [y](#same)\n",
            HtmlDialect::Html {
                section: Some("note-3"),
            },
        );
        assert!(html.contains("<h1 id=\"note-3-a-b-c\">"), "{html}");
        assert!(html.contains("id=\"note-3-same\""), "{html}");
        assert!(html.contains("id=\"note-3-same-1\""), "{html}");
        assert!(html.contains("href=\"#note-3-a-b-c\""), "{html}");
        assert!(html.contains("href=\"#note-3-same\""), "{html}");
    }

    #[test]
    fn only_local_files_that_are_not_images_become_links() {
        let html = render(
            "![](a/doc.pdf) ![clip](v.mp4) ![](pic.PNG) ![b](https://img.shields.io/x.y/z) \
             [![](in.pdf)](https://e.org)",
            PAGE,
        );
        assert!(html.contains("<a href=\"a/doc.pdf\">doc.pdf</a>"), "{html}");
        assert!(html.contains("<a href=\"v.mp4\">clip</a>"), "{html}");
        assert!(html.contains("<img src=\"pic.PNG\""), "{html}");
        assert!(html.contains("<img src=\"https://img.shields.io"), "{html}");
        assert!(
            html.contains("<a href=\"https://e.org\">in.pdf</a>"),
            "{html}"
        );
    }

    #[test]
    fn enml_has_no_forbidden_markup() {
        let html = render(
            "- [x] done\n- [ ] open\n\n```js\nlet a;\n```\n\nText[^1] [o](Other.md) \
             ![](gone.png) <me@example.com> [w](https://e.org)\n\n[^1]: Foot\n",
            HtmlDialect::Enml,
        );
        for bad in ["<input", " class=", " id=", "Other.md", "<img", "href=\"#"] {
            assert!(!html.contains(bad), "{bad} in {html}");
        }
        assert!(html.contains("<en-todo checked=\"true\"/>done"), "{html}");
        assert!(html.contains("<en-todo checked=\"false\"/>open"), "{html}");
        assert!(html.contains("gone.png"), "{html}");
        assert!(html.contains("mailto:me@example.com"), "{html}");
        assert!(html.contains("<a href=\"https://e.org\">w</a>"), "{html}");
        assert!(html.contains("<sup>1</sup>"), "{html}");
    }
}
