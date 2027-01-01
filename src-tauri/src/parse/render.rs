use pulldown_cmark::{CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;

use crate::parse::scanner::split_alias;
use jasper_core::link_path::{local_target, percent_encode_href};
use jasper_core::link_resolver::LinkIndex;

/// Heading metadata extracted while rendering a Markdown note for Publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishHeading {
    pub level: u8,
    pub text: String,
    pub id: String,
}

/// Result of rendering a Markdown note for Jasper Publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPublishPage {
    pub html: String,
    pub headings: Vec<PublishHeading>,
    pub plain_excerpt: String,
    /// Raw targets of the `[[links]]` and `![[embeds]]` on the page, and its
    /// inline tags. Read from the text that is rendered, so nothing hidden in
    /// a `%%comment%%` reaches the public search index or link graph.
    pub wikilinks: Vec<String>,
    pub tags: Vec<String>,
}

/// [`render_with`] without a note: Markdown destinations stay as written.
pub fn render(markdown: &str, resolve_wikilink: impl Fn(&str) -> Option<String>) -> String {
    render_with(markdown, resolve_wikilink, |_| None)
}

/// Render the text of the note `source`, whose links lead to `vault_files`.
/// Every resolved link and image names its file by vault path, so the frontend
/// needs no note to follow a relative one.
pub fn render_note(markdown: &str, source: &str, vault_files: &[String]) -> String {
    let index = LinkIndex::new(vault_files);
    render_with(
        markdown,
        |target| index.resolve_from(target, source),
        |dest| {
            let (path, fragment) = local_target(dest)?;
            let mut href = percent_encode_href(&index.resolve_path_from(&path, source)?);
            if let Some(f) = fragment {
                href.push('#');
                href.push_str(f);
            }
            Some(href)
        },
    )
}

/// Render `markdown` to sanitized HTML with resolved wikilinks.
///
/// `resolve_wikilink` is called with the raw link target (e.g. `"Welcome"`)
/// and should return either a vault-relative path (used as the `href`) or
/// `None` to render as unresolvable (still emits an `<a>` with
/// `data-wikilink` so the frontend can style broken links).
///
/// Output is passed through an ammonia `Builder` before return: pulldown-cmark
/// emits raw HTML blocks/inline HTML verbatim per the CommonMark spec, so a
/// note containing `<script>` or `onerror=` would otherwise reach the frontend
/// reading-view `innerHTML` sink unstripped. The builder starts from ammonia's
/// defaults (drops `<script>`, event-handler attributes, `javascript:` URIs,
/// keeps normal markdown-rendered tags) and additionally allows the `class`
/// attribute plus — per tag, by name — the four `data-*` attributes the
/// renderer itself emits, so the unresolved-wikilink markup (`data-wikilink`,
/// `wikilink-unresolved`) the frontend relies on survives. Raw-HTML `data-*`
/// written in a note is stripped (see the note at the builder below).
/// The frontend additionally runs DOMPurify as defense-in-depth (§8 XSS gate).
///
/// Media embeds (§3/§8): `audio`, `video`, and `source` are NOT in ammonia's
/// default tag set, and the `jasper-vault` URL scheme is NOT in its default
/// scheme set — both are added below so media embeds rendered from
/// `![[media.png]]` survive sanitization. The frontend rewrites the
/// vault-relative `src` we emit here into a `jasper-vault://<token>/…` URL
/// after sanitization (reading_view.js::_rewriteMediaSrcs), keeping the parser
/// pure and token-free; the scheme allowlist is defensive insurance for any
/// raw-HTML `<img src="jasper-vault://…">` block a note might contain.
///
/// `resolve_md_dest` gets the destination of each Markdown link and image as
/// written and returns a finished href, or `None` to keep it.
fn render_with(
    markdown: &str,
    resolve_wikilink: impl Fn(&str) -> Option<String>,
    resolve_md_dest: impl Fn(&str) -> Option<String>,
) -> String {
    // Pre-process `![[embed]]` and `[[wikilink]]` syntax in a single scan
    // before handing off to pulldown-cmark (see `preprocess_links`).
    // Frontmatter is dropped, as in Obsidian (it shows in the properties
    // panel). Handed to pulldown-cmark, which runs without the YAML metadata
    // option, `---` became `<hr>` and the YAML a setext heading; it must also
    // never reach `preprocess_links`, so `[[links]]` in YAML stay unrendered.
    let body = crate::parse::extract::skip_frontmatter(markdown);
    let stripped = strip_comments(body);
    let preprocessed = preprocess_links(&stripped, &resolve_wikilink);

    // ENABLE_MATH (§8 MathJax): turns `$...$`/`$$...$$` into
    // `<span class="math math-inline">`/`<span class="math math-display">`
    // (delimiters stripped, raw TeX left as the span's text content) instead
    // of passing the `$` literally through as plain text. This is the ONLY
    // server-side hook math rendering needs — the frontend's mathjax.js
    // postprocessor gates on the `.math` selector and does the actual TeX
    // typeset client-side. `class` is already a generic allowed attribute
    // below with no value allowlist, so `math`/`math-inline`/`math-display`
    // survive ammonia unstripped; `span` is one of ammonia's default tags.
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(&preprocessed, opts);
    // Obsidian syntax pulldown lacks: `==highlights==`, `> [!callouts]`,
    // and anchor-safe footnotes (see `inline.rs`).
    let mut events = super::inline::transform(parser);
    for ev in &mut events {
        if let Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) = ev {
            if let Some(href) = resolve_md_dest(dest_url) {
                *dest_url = CowStr::from(href);
            }
        }
    }

    let mut html_output = String::with_capacity(preprocessed.len() + 128);
    pulldown_cmark::html::push_html(&mut html_output, events.into_iter());
    let html_output = apply_image_sizes(&html_output);

    // Sanitize: strip raw HTML / event-handler attributes / dangerous URIs
    // before the string leaves the backend. This is the primary XSS gate;
    // the frontend re-sanitizes with DOMPurify as defense-in-depth. We keep
    // `class` so frontend CSS hooks survive the sanitize pass, and allow
    // `data-*` ONLY by exact name on the tag that carries it — a blanket
    // `data-` prefix looks inert, but the frontend's delegated `[data-action]`
    // click handler (events.js) runs any surviving `data-action` as an app
    // command, so a note's raw `<span data-action="create-base">` could drive
    // the app on click (the CVE-2026-104077 shape: "just data" promoted into
    // an action by a consumer). The frontend DOMPurify config mirrors these
    // names (reading_view.js) — by name only, it has no per-tag form; this
    // pass is what scopes each to its tag. Ammonia passes relative URLs (e.g.
    // `src="Notes/photo.png"`) through unchanged, so the vault-relative `src`
    // emitted by `preprocess_links` reaches the frontend for its rewrite.
    ammonia::Builder::default()
        .add_generic_attributes(&["class"])
        // KEEP IN SYNC with the five emitted attributes above and with
        // `_DOMPURIFY_MEDIA_CONFIG` (src/js/editor/reading_view.js).
        .add_tag_attributes("a", &["data-wikilink"])
        .add_tag_attributes("span", &["data-embed"])
        .add_tag_attributes("div", &["data-callout", "data-callout-fold"])
        // Task status character (`[-]` etc.), a CSS hook only (tasks_tags.rs).
        .add_tag_attributes("li", &["data-task"])
        // Media embed tags (§3/§8): `audio`/`video`/`source` are absent from
        // ammonia's default tag set, and even after allowlisting the tags
        // themselves ammonia does not by default permit `src` on them — so a
        // raw `<audio src="x.mp3">` block would render tag-intact but
        // src-stripped, defeating the embed. Allow `src` (+ the boolean
        // `controls` affordance) on each so media embeds survive intact.
        // (Plain markdown `![[x.png]]` → `<img src=…>` needs none of this —
        // `img`+`src`+`alt` are already default-allowed; this is for raw-HTML
        // media blocks and the frontend's `<audio>`/`<video>` post-processor.)
        .add_tags(&["audio", "video", "source"])
        .add_tag_attributes("audio", &["src", "controls"])
        .add_tag_attributes("video", &["src", "controls"])
        .add_tag_attributes("source", &["src"])
        // Task lists and table column alignment, as pulldown-cmark writes them.
        // `<input>` is not in ammonia's default set, so `- [ ]` lost its
        // checkbox. Every surviving `<input>` (a raw-HTML one too) is forced
        // to a disabled checkbox: only `checked` is kept from the source and
        // `type`/`disabled` are overwritten, so a note cannot plant a text,
        // file or image input. A cell's `style` survives only as one of the
        // three exact `text-align` values (`keep_table_alignment`).
        .add_tags(&["input"])
        .add_tag_attributes("input", &["checked", "data-task"])
        .set_tag_attribute_value("input", "type", "checkbox")
        .set_tag_attribute_value("input", "disabled", "")
        .set_tag_attribute_value("input", "class", "task-list-item-checkbox")
        .add_tag_attributes("th", &["style"])
        .add_tag_attributes("td", &["style"])
        .attribute_filter(keep_table_alignment)
        // Callout title/content carry `dir="auto"` (RTL text); footnote
        // refs/definitions carry `id`s for their anchors and backrefs.
        // Scoped to the two tags inline.rs emits them on, and every id is
        // prefixed (`user-content-`) so raw-HTML ids in a note can't clobber
        // app globals (DOM clobbering) or collide with app element ids.
        .add_tag_attributes("div", &["dir", "id"])
        .add_tag_attributes("sup", &["id"])
        .id_prefix(Some(super::inline::ID_PREFIX))
        // `jasper:`/`obsidian:` deep links: clicks are intercepted in-app and
        // validated by `deep_link::parse` (commands/deep_link.rs); if that
        // ever misses, nav_policy still confirms before any OS handoff.
        .add_url_schemes(&["jasper-vault", "jasper", "obsidian"])
        .clean(&html_output)
        .to_string()
}

/// Render `markdown` to sanitized static-site HTML for Jasper Publish.
///
/// Shares the wikilink/comment/callout/highlight/footnote pipeline as [`render`],
/// while additionally:
/// - Resolving embeds separately from wikilinks so static asset paths work.
/// - Converting soft line breaks to `<br>` when `strict_line_breaks == false`.
/// - Emitting deterministic `id` attributes on `h1`..`h6` for the TOC outline.
/// - Extracting a plain-text excerpt for search indexing & hover previews.
///
/// Unlike [`render`]'s, these resolvers return a finished href: relative to the
/// page, percent-encoded, with its `#anchor`. `resolve_md_dest` gets the
/// destination of each Markdown link and image as written; `None` keeps it.
pub fn render_for_publish(
    markdown: &str,
    strict_line_breaks: bool,
    resolve_wikilink: impl Fn(&str) -> Option<String>,
    resolve_embed: impl Fn(&str) -> Option<String>,
    resolve_md_dest: impl Fn(&str) -> Option<String>,
) -> RenderedPublishPage {
    let body = crate::parse::extract::skip_frontmatter(markdown);
    let stripped = strip_comments(body);
    let (preprocessed, wikilinks, tags) =
        preprocess_links_for_publish(&stripped, &resolve_wikilink, &resolve_embed);

    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let parser = Parser::new_ext(&preprocessed, opts);
    let mut events = super::inline::transform(parser);
    for ev in &mut events {
        match ev {
            Event::SoftBreak if !strict_line_breaks => *ev = Event::HardBreak,
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                if let Some(href) = resolve_md_dest(dest_url) {
                    *dest_url = CowStr::from(href);
                }
            }
            _ => {}
        }
    }

    let (events, headings, plain_excerpt) = annotate_headings_and_excerpt(events);
    let mut html_output = String::with_capacity(preprocessed.len() + 128);
    pulldown_cmark::html::push_html(&mut html_output, events.into_iter());
    let html_output = apply_image_sizes(&html_output);

    let clean_html = ammonia::Builder::default()
        .add_generic_attributes(&["class"])
        .add_tag_attributes("a", &["data-wikilink"])
        .add_tag_attributes("span", &["data-embed"])
        .add_tag_attributes("div", &["data-callout", "data-callout-fold", "dir", "id"])
        .add_tag_attributes("li", &["data-task"])
        .add_tag_attributes("sup", &["id"])
        .add_tag_attributes("h1", &["id"])
        .add_tag_attributes("h2", &["id"])
        .add_tag_attributes("h3", &["id"])
        .add_tag_attributes("h4", &["id"])
        .add_tag_attributes("h5", &["id"])
        .add_tag_attributes("h6", &["id"])
        .add_tags(&["audio", "video", "source"])
        .add_tag_attributes("audio", &["src", "controls"])
        .add_tag_attributes("video", &["src", "controls"])
        .add_tag_attributes("source", &["src"])
        // Same task-list and table-alignment rules as `render`.
        .add_tags(&["input"])
        .add_tag_attributes("input", &["checked", "data-task"])
        .set_tag_attribute_value("input", "type", "checkbox")
        .set_tag_attribute_value("input", "disabled", "")
        .set_tag_attribute_value("input", "class", "task-list-item-checkbox")
        .add_tag_attributes("th", &["style"])
        .add_tag_attributes("td", &["style"])
        .attribute_filter(keep_table_alignment)
        .id_prefix(Some(super::inline::ID_PREFIX))
        .clean(&html_output)
        .to_string();

    RenderedPublishPage {
        html: clean_html,
        headings,
        plain_excerpt,
        wikilinks,
        tags,
    }
}

/// Ammonia attribute filter: a `th`/`td` `style` survives only as the exact
/// value pulldown-cmark writes for a column alignment, so no other CSS from a
/// note's raw HTML reaches a table cell. Every other attribute passes (the
/// allowlist has already run).
fn keep_table_alignment<'u>(
    element: &str,
    attribute: &str,
    value: &'u str,
) -> Option<std::borrow::Cow<'u, str>> {
    if attribute == "style" && matches!(element, "th" | "td") {
        return matches!(
            value,
            "text-align: left" | "text-align: center" | "text-align: right"
        )
        .then_some(std::borrow::Cow::Borrowed(value));
    }
    Some(std::borrow::Cow::Borrowed(value))
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn slugify_heading(text: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "section".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn annotate_headings_and_excerpt<'a>(
    events: Vec<Event<'a>>,
) -> (Vec<Event<'a>>, Vec<PublishHeading>, String) {
    let mut out = Vec::with_capacity(events.len() + 16);
    let mut headings = Vec::new();
    let mut used_ids: HashMap<String, usize> = HashMap::new();
    let mut excerpt = String::new();
    let mut in_code_block = false;
    let mut i = 0;

    while i < events.len() {
        match &events[i] {
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
                out.push(events[i].clone());
                i += 1;
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                out.push(events[i].clone());
                i += 1;
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let lvl = heading_level_num(*level);
                let mut inner = Vec::new();
                let mut text = String::new();
                i += 1;
                while i < events.len() {
                    if matches!(events[i], Event::End(TagEnd::Heading(_))) {
                        i += 1;
                        break;
                    }
                    match &events[i] {
                        Event::Text(t) | Event::Code(t) => text.push_str(t),
                        _ => {}
                    }
                    inner.push(events[i].clone());
                    i += 1;
                }
                let base = format!("h-{}", slugify_heading(&text));
                let count = used_ids.entry(base.clone()).or_insert(0);
                *count += 1;
                let raw_id = if *count == 1 {
                    base
                } else {
                    format!("{base}-{}", *count)
                };
                let prefixed_id = format!("{}{}", super::inline::ID_PREFIX, raw_id);
                headings.push(PublishHeading {
                    level: lvl,
                    text: text.trim().to_owned(),
                    id: prefixed_id,
                });
                out.push(Event::Html(CowStr::from(format!(
                    "<h{lvl} id=\"{raw_id}\">"
                ))));
                out.extend(inner);
                out.push(Event::Html(CowStr::from(format!("</h{lvl}>"))));
            }
            Event::Text(t) if !in_code_block && excerpt.len() < 280 => {
                if !excerpt.is_empty() && !excerpt.ends_with(' ') {
                    excerpt.push(' ');
                }
                excerpt.push_str(t.trim());
                out.push(events[i].clone());
                i += 1;
            }
            _ => {
                out.push(events[i].clone());
                i += 1;
            }
        }
    }
    let clean_excerpt: String = excerpt
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(220)
        .collect();
    (out, headings, clean_excerpt)
}

/// [`preprocess_links`] for a published page. Also returns the link targets and
/// tags of the same scan.
fn preprocess_links_for_publish(
    s: &str,
    resolve_wikilink: &impl Fn(&str) -> Option<String>,
    resolve_embed: &impl Fn(&str) -> Option<String>,
) -> (String, Vec<String>, Vec<String>) {
    use crate::parse::scanner::{scan, Span};
    let mut out = String::with_capacity(s.len() + 64);
    let (mut wikilinks, mut tags) = (Vec::new(), Vec::new());
    scan(s, |span| match span {
        Span::Text(t) => out.push_str(t),
        Span::Tag { name, .. } => tags.push(name.to_owned()),
        Span::Link(link) => {
            let target = split_alias(link.inner).0.trim();
            if !target.is_empty() {
                wikilinks.push(target.to_owned());
            }
            let resolve = |target: &str| {
                if link.is_embed {
                    resolve_embed(target)
                } else {
                    resolve_wikilink(target)
                }
            };
            emit_link(
                link.inner,
                link.is_embed,
                &s[link.range.clone()],
                Hrefs::Finished,
                &resolve,
                &mut out,
            );
        }
    });
    (out, wikilinks, tags)
}

/// What the resolver passed to [`emit_link`] returns.
#[derive(Clone, Copy, PartialEq)]
enum Hrefs {
    /// A raw vault path; the target's `#subpath` is appended for the frontend.
    VaultPaths,
    /// A complete URL of the published site, anchor included.
    Finished,
}

/// Does this published URL lead to a page or a PDF? Those cannot be shown by an
/// `<img>`, so an embed of one becomes a link.
fn is_page_url(href: &str) -> bool {
    let path = href.split('#').next().unwrap_or(href);
    path.is_empty()
        || path.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("pdf")
        })
}

/// Rewrite `![[embed]]` and `[[wikilink]]` syntax to HTML, skipping fenced and
/// inline code, by driving the ONE shared code-skip scanner
/// ([`crate::parse::scanner::scan`]) instead of a private state machine. This
/// used to be a 5th hand-maintained copy of that scanner (the module doc on
/// `scanner.rs` still warns about drift); routing it through `scan` means a
/// fence/boundary fix can never again land in the extractor but miss the
/// renderer. `Text` spans (which include inline/fenced code and the bytes of
/// any `#tag`) pass through verbatim; each `Link` span is rewritten by
/// [`emit_link`].
///
/// Resolved targets are emitted as raw HTML (`<img>` / `<a>`) with every
/// interpolated value html-escaped, NOT as markdown `![alt](href)` /
/// `[alias](href)`. A markdown link destination can't contain a space without
/// `<…>` bracketing (and downloaded media / multi-word note filenames very
/// commonly contain spaces), so the markdown form silently rendered as literal
/// text; even bracketed, pulldown-cmark percent-encodes the URL and that
/// double-encodes against the frontend's own per-segment encode. Emitting the
/// tag directly keeps `src`/`href` a raw vault-relative path for
/// reading_view.js to rewrite. It also closes an injection: interpolating the
/// alias into markdown alt/link text let a crafted alias like
/// `![[real.png|x](https://evil/track)]]` break out and inject an
/// attacker-chosen destination; html-escaping the alias makes it inert text.
fn preprocess_links(s: &str, resolve: &impl Fn(&str) -> Option<String>) -> String {
    use crate::parse::scanner::{scan, Span};
    let mut out = String::with_capacity(s.len() + 64);
    scan(s, |span| match span {
        Span::Text(t) => out.push_str(t),
        // `#tag` bytes are also delivered inside the surrounding `Text`, so the
        // non-consuming Tag annotation is ignored here — tags render verbatim.
        Span::Tag { .. } => {}
        Span::Link(link) => emit_link(
            link.inner,
            link.is_embed,
            &s[link.range],
            Hrefs::VaultPaths,
            resolve,
            &mut out,
        ),
    });
    out
}

/// Emit the HTML for one scanned `[[…]]` / `![[…]]` span. `inner` is the text
/// between the brackets, `is_embed` selects `<img>` vs `<a>`, and `raw` is the
/// whole matched source (`![[…]]` / `[[…]]`) used to pass an empty-target link
/// through verbatim. Every interpolated value (`href`, `alias`, `target`) is
/// html-escaped, so a space or paren in a path — or a `]`/`(` in a crafted
/// alias — can neither break the markup nor inject an attacker-chosen
/// destination. Unresolved targets keep their styled `embed-unresolved` /
/// `wikilink-unresolved` placeholders. In the app a click on `[[#Heading]]` is
/// handled, so there it is not shown as unresolved.
fn emit_link(
    inner: &str,
    is_embed: bool,
    raw: &str,
    hrefs: Hrefs,
    resolve: &impl Fn(&str) -> Option<String>,
    out: &mut String,
) {
    // `[[Target|Alias]]`, or `[[Target\|Alias]]` in a table.
    let (target, alias) = split_alias(inner);
    let mut target = target.trim();
    // `![[img.png#invert]]` / `![[img.png#invert|300]]`: a dark-mode display
    // hint, not part of the file name. Only honored on image targets so a note
    // embed of a heading literally named "invert" keeps its anchor.
    let mut invert = false;
    if is_embed {
        if let Some(t) = target.strip_suffix("#invert") {
            if is_image_target(t.trim_end()) {
                target = t.trim_end();
                invert = true;
            }
        }
    }
    // No `|alias`: the visible/alt text is the target, minus any `#invert`,
    // with its subpath as a breadcrumb (`Note > Heading`, as Obsidian shows it).
    let breadcrumb;
    let alias = match alias {
        Some(a) => a.trim(),
        None => {
            breadcrumb = link_display_text(target);
            // `[[#]]` has no text left; show the source rather than nothing.
            if breadcrumb.is_empty() {
                target
            } else {
                breadcrumb.as_str()
            }
        }
    };
    if target.is_empty() {
        // `[[]]` / `![[|x]]` — not a valid link; emit the source verbatim.
        out.push_str(raw);
        return;
    }
    match resolve(target) {
        Some(href) => {
            if is_embed && hrefs == Hrefs::Finished && is_page_url(&href) {
                out.push_str(&format!(
                    "<a class=\"wikilink\" href=\"{}\">{}</a>",
                    html_escape(&href),
                    html_escape(alias)
                ));
            } else if is_embed {
                // A note embed keeps its `#subpath` so the frontend can
                // transclude just that part.
                let part = match target.find('#') {
                    Some(i) if href.ends_with(".md") => &target[i..],
                    _ => "",
                };
                // Audio/video get their own element: as an `<img>` a video
                // showed one still frame and a click opened the image viewer.
                // `src` stays vault-relative for _rewriteMediaSrcs; ammonia
                // and DOMPurify both allow `src`/`controls` on these tags.
                if let Some(tag) = media_tag(&href) {
                    out.push_str(&format!(
                        "<{tag} src=\"{}\" controls></{tag}>",
                        html_escape(&href)
                    ));
                    return;
                }
                // The stray `</img>` is dropped by ammonia. It is there because
                // a line that is one complete tag and nothing else starts a
                // CommonMark HTML block, and everything up to the next blank
                // line would then be shown as raw Markdown.
                out.push_str(&format!(
                    "<img src=\"{}{}\" alt=\"{}\"{}></img>",
                    html_escape(&href),
                    html_escape(part),
                    html_escape(alias),
                    if invert { " class=\"img-invert\"" } else { "" }
                ));
            } else {
                // Keep `#heading` / `#^block` so a click can scroll to it.
                let subpath = match target.find('#') {
                    Some(i) if hrefs == Hrefs::VaultPaths => &target[i..],
                    _ => "",
                };
                out.push_str(&format!(
                    "<a href=\"{}{}\">{}</a>",
                    html_escape(&href),
                    html_escape(subpath),
                    html_escape(alias)
                ));
            }
        }
        None => {
            if is_embed {
                // `<span>` (not `<a>`) so it isn't clickable as a link; the
                // frontend can swap it for a "create this file" affordance.
                out.push_str(&format!(
                    "<span class=\"embed-unresolved\" data-embed=\"{}\">{}</span>",
                    html_escape(target),
                    html_escape(alias)
                ));
            } else {
                // `[[#Heading]]` names no file, so there is none to miss: the
                // app opens it in the note it stands in. On a published page
                // `href="#"` would only jump to the top, so there it stays
                // marked as a link that leads nowhere.
                let class =
                    if hrefs == Hrefs::VaultPaths && target.len() > 1 && target.starts_with('#') {
                        ""
                    } else {
                        " class=\"wikilink-unresolved\""
                    };
                out.push_str(&format!(
                    "<a href=\"#\" data-wikilink=\"{}\"{class}>{}</a>",
                    html_escape(target),
                    html_escape(alias)
                ));
            }
        }
    }
}

/// Obsidian's text for a link with no alias (app.js 1.15.1):
/// `target.split("#").filter(nonEmpty).join(" > ")`, so `Note#A#B` reads
/// `Note > A > B` and a same-note `#Heading` reads `Heading`.
fn link_display_text(target: &str) -> String {
    target
        .split('#')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" > ")
        .trim()
        .to_string()
}

/// True when `target` names a raster/vector image by extension (case-insensitive).
fn is_image_target(target: &str) -> bool {
    const EXTS: [&str; 9] = [
        "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "avif", "ico",
    ];
    target
        .rsplit_once('.')
        .is_some_and(|(_, ext)| EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)))
}

/// `"audio"` / `"video"` for a media embed target, else `None`. Extension
/// sets match the attachment view (`view_mounts.js::_ATTACHMENT_KINDS`).
fn media_tag(path: &str) -> Option<&'static str> {
    const AUDIO: [&str; 5] = ["mp3", "wav", "m4a", "ogg", "flac"];
    const VIDEO: [&str; 4] = ["mp4", "webm", "mov", "ogv"];
    let (_, ext) = path.rsplit_once('.')?;
    if AUDIO.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        Some("audio")
    } else if VIDEO.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
        Some("video")
    } else {
        None
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Find a `%%` that is exactly two percent signs (not part of a longer run),
/// at or after `from`. `%%%%` therefore never opens-and-closes a comment that
/// could swallow the document (Obsidian 1.13.2).
fn find_comment_marker(s: &str, from: usize) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i + 1 < b.len() {
        if b[i] == b'%' {
            let mut j = i;
            while j < b.len() && b[j] == b'%' {
                j += 1;
            }
            if j - i == 2 {
                return Some(i);
            }
            i = j;
        } else {
            i += 1;
        }
    }
    None
}

/// Remove `%%comment%%` regions. Skipped entirely when the non-code markers are
/// unbalanced so a stray `%%` cannot hide the rest of the note. Fenced and
/// inline code are left alone.
fn strip_comments(s: &str) -> String {
    if find_comment_marker(s, 0).is_none() {
        return s.to_string();
    }
    // Mask code regions so markers inside them are ignored: an odd number of
    // `%%` inside code must NOT abort stripping real `%%comment%%` in prose.
    let mut out = String::with_capacity(s.len());
    let mut in_comment = false;
    let code_ranges = crate::parse::scanner::code_ranges(s);
    // `code_ranges` are sorted and do not overlap, and markers come in
    // increasing order, so one forward cursor answers "in code?". Scanning
    // every range per marker was O(markers x spans).
    let mut next_range = 0;
    let mut pos = 0;
    let mut from = 0;
    while let Some(p) = find_comment_marker(s, from) {
        from = p + 2;
        while next_range < code_ranges.len() && code_ranges[next_range].end <= p {
            next_range += 1;
        }
        if code_ranges.get(next_range).is_some_and(|r| r.start <= p) {
            continue;
        }
        if !in_comment {
            out.push_str(&s[pos..p]);
        }
        in_comment = !in_comment;
        pos = p + 2;
    }
    if in_comment {
        // Unbalanced once code markers were excluded: restore the original.
        return s.to_string();
    }
    out.push_str(&s[pos..]);
    out
}

/// Turn Obsidian-style `|200` / `|200x100` alt-text size hints on `<img>` into
/// `width`/`height` attributes (`![[a.png|200]]`, `![alt|200](url)`,
/// `![200](url)`). The size token is removed from the alt text.
fn apply_image_sizes(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<img ") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let Some(end) = after.find('>') else {
            out.push_str(after);
            return out;
        };
        out.push_str(&size_img_tag(&after[..end]));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn size_img_tag(tag: &str) -> String {
    let Some(a) = tag.find("alt=\"") else {
        return tag.to_string();
    };
    let vs = a + 5;
    let Some(len) = tag[vs..].find('"') else {
        return tag.to_string();
    };
    let alt = &tag[vs..vs + len];
    let (text, size) = match alt.rsplit_once('|') {
        // In a table the separator is written `\|`.
        Some((t, s)) => (t.strip_suffix('\\').unwrap_or(t), s),
        None => ("", alt),
    };
    let (w, h) = match size.split_once('x') {
        Some((w, h)) => (w, Some(h)),
        None => (size, None),
    };
    let digits = |x: &str| !x.is_empty() && x.len() <= 5 && x.bytes().all(|c| c.is_ascii_digit());
    if !digits(w) || h.is_some_and(|h| !digits(h)) {
        return tag.to_string();
    }
    let mut new = String::new();
    new.push_str(&tag[..vs]);
    new.push_str(text);
    new.push_str(&tag[vs + len..]);
    new.push_str(&format!(" width=\"{w}\""));
    if let Some(h) = h {
        new.push_str(&format!(" height=\"{h}\""));
    }
    new
}

#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;
