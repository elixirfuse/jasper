//! Per-page HTML conversion for the HTML importer: title/heading
//! inspection, body cleanup, media-attachment scanning, and the hand-off
//! to the crate's HTML-to-Markdown converter.
//!
//! This is the port of the reference `html/convert.ts`, with one deliberate
//! simplification: the reference extracts main content with Defuddle (a
//! readability engine with per-site extractors). Here extraction is
//! structural — noise elements (`nav`, `header`, `footer`, `aside`,
//! `script`, `style`, `template`, `noscript`, `form`) are dropped, a
//! `<main>` root, or a page's only `<article>`, is preferred, and headings are
//! standardized (a heading duplicating the page title is dropped, the
//! remaining `h1`s demote to `h2` so the note title stays the only H1) —
//! which reproduces the reference recordings on the fixture pages without
//! porting a full readability engine.
//!
//! The reference pipeline also protects attribute references and element
//! ids with placeholder tokens while the extractor runs, then restores
//! them; the structural pruner never rewrites references, so no token
//! round-trip is needed.

use crate::html_to_md::{
    exceeds_html_limits, html_to_markdown_with_options, HtmlToMarkdownOptions,
};
use html5ever::{Attribute, LocalName, Namespace, QualName};
use markup5ever_rcdom::{Node, NodeData, RcDom};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// A parsed page's metadata: what the note should be named from, and where
/// its heading anchors point (for cross-page fragment links).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DocumentMeta {
    /// The `<title>` tag's text, collapsed and trimmed.
    pub title_tag: String,
    /// The first `h1` heading's text in document order (the middle rung of
    /// the title precedence: tag, h1, file name — the reference's
    /// extraction only promotes a page's top-level heading to its title).
    pub first_heading: String,
    /// `id -> heading text` for every heading carrying an id.
    pub headings: HashMap<String, String>,
}

/// Extract a page's title candidates and heading-anchor map.
pub fn inspect_document(html: &str) -> DocumentMeta {
    let dom = parse_document(html);
    fix_document_urls(&dom.document);
    let title_tag = find_first(&dom.document, &["title"])
        .map(|node| normalized_text(&node))
        .unwrap_or_default();
    const MAX_HEADING_TEXT_BYTES: usize = 4_096;
    let mut first_heading = String::new();
    let mut headings = HashMap::new();
    let mut heading_nodes = Vec::new();
    collect_outermost(
        &dom.document,
        &["h1", "h2", "h3", "h4", "h5", "h6"],
        &mut heading_nodes,
    );
    for node in heading_nodes {
        let text = normalized_text(&node);
        if first_heading.is_empty() && !text.is_empty() && matches_any(&node, &["h1"]) {
            first_heading = text.clone();
        }
        if let Some(id) = get_attr(&node, "id") {
            if !id.is_empty() && !text.is_empty() {
                let capped = if text.len() > MAX_HEADING_TEXT_BYTES {
                    let mut end = MAX_HEADING_TEXT_BYTES;
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    text[..end].to_string()
                } else {
                    text
                };
                headings.insert(id, capped);
            }
        }
    }
    DocumentMeta {
        title_tag,
        first_heading,
        headings,
    }
}

/// Elements with one of the given names, in document order, not looking
/// inside one that matched.
fn collect_outermost(node: &Handle, names: &[&str], out: &mut Vec<Handle>) {
    if matches_any(node, names) {
        out.push(node.clone());
        return;
    }
    for child in children_of(node) {
        collect_outermost(&child, names, out);
    }
}

/// Note-title precedence: `<title>` tag, then the first `h1`, then the
/// source file name. A trailing `.html`/`.htm` on the chosen title is
/// stripped (a document titled `index.html` must not become
/// `index.html.md`), falling back to the file name when nothing usable
/// remains.
pub fn html_note_title(title_tag: &str, first_heading: &str, basename: &str) -> String {
    let chosen = if !title_tag.trim().is_empty() {
        title_tag.trim().to_string()
    } else if !first_heading.trim().is_empty() {
        first_heading.trim().to_string()
    } else {
        basename.to_string()
    };
    let lower = chosen.to_lowercase();
    let stripped = if lower.ends_with(".html") {
        chosen[..chosen.len() - 5].to_string()
    } else if lower.ends_with(".htm") {
        chosen[..chosen.len() - 4].to_string()
    } else {
        chosen
    };
    if stripped.trim().is_empty() {
        basename.to_string()
    } else {
        stripped
    }
}

/// What one page conversion needs from its importer.
pub struct ConvertOptions<'a> {
    /// Extract the page's main content (drop site chrome). Mirrors the
    /// reference importer's `extractMainContent` setting.
    pub extract_main: bool,
    /// The title the note will carry; an `h1` duplicating it is dropped
    /// during extraction so the note title is not repeated as a heading.
    pub note_title: &'a str,
    /// Whether `note_title` came from the `<title>` tag (only then is the
    /// duplicate-`h1` drop applied, matching the reference).
    pub title_from_tag: bool,
    /// Resolve one media source (`raw src value`, element tag name) to the
    /// vault path the attachment was written at, or `None` to leave the
    /// element untouched. Called at most once per distinct source value,
    /// except `data:` URLs: those carry their own bytes, may be megabytes
    /// long, and are passed through each time rather than remembered.
    pub resolve_attachment: &'a mut dyn FnMut(&str, &str) -> Option<String>,
}

/// One converted page.
pub struct ConvertedDocument {
    /// The page body as markdown.
    pub markdown: String,
    /// `(raw source value, vault path)` for every attachment written.
    /// Read by pure-conversion callers (tests, hosts); the importer
    /// reports writes through the attachment base instead.
    #[allow(dead_code)]
    pub attachments: Vec<(String, String)>,
    /// Source values the resolver declined (remote URLs, missing files);
    /// their elements are left as converted. Read by pure-conversion
    /// callers; the importer reports its own declines with reasons.
    #[allow(dead_code)]
    pub skipped: Vec<String>,
    /// The page was still over the converter's limits after its inline
    /// images were moved out, so `markdown` is bare text.
    pub plain_text: bool,
}

/// Convert one page: clean the document, carry its media through the
/// attachment resolver, and convert the remainder to markdown.
pub fn convert_document(html: &str, opts: ConvertOptions) -> ConvertedDocument {
    let dom = parse_document(html);
    fix_document_urls(&dom.document);

    let body = find_first(&dom.document, &["body"]).unwrap_or_else(|| dom.document.clone());
    let mut root = body;
    // Kept alive for the fallback below: `root` may point into it.
    let fallback_dom;
    if opts.extract_main {
        remove_noise(&root);
        root = find_first(&root, &["main"])
            .or_else(|| single_article(&root))
            .unwrap_or(root);
        drop_duplicate_title_heading(&root, opts.note_title, opts.title_from_tag);
        demote_h1_headings(&root);
        if !is_usable_extraction(&root) {
            // The reference converts the original page when extraction
            // leaves nothing usable (`convert.ts`): a body wrapped in
            // `<form>` or `<header>` otherwise became an empty note. The
            // extraction edited the tree in place, so parse it afresh.
            fallback_dom = parse_document(html);
            fix_document_urls(&fallback_dom.document);
            root = find_first(&fallback_dom.document, &["body"])
                .unwrap_or_else(|| fallback_dom.document.clone());
        }
    }

    let mut state = MediaState {
        seen: HashMap::new(),
        attachments: Vec::new(),
        skipped: Vec::new(),
    };
    {
        let resolve = &mut *opts.resolve_attachment;
        process_media(&root, resolve, &mut state);
    }

    let body_html = serialize(&root);
    let plain_text = exceeds_html_limits(&body_html);
    let raw_map: HashMap<String, String> = state
        .attachments
        .iter()
        .map(|(raw, path)| (raw.clone(), path.clone()))
        .collect();
    let options = HtmlToMarkdownOptions::new().with_rewriter(move |url: &str| {
        raw_map.get(url).cloned().unwrap_or_else(|| url.to_string())
    });
    let markdown = html_to_markdown_with_options(&body_html, &options);

    ConvertedDocument {
        markdown,
        attachments: state.attachments,
        skipped: state.skipped,
        plain_text,
    }
}

// ---------------------------------------------------------------------------
// DOM helpers over markup5ever_rcdom.
// ---------------------------------------------------------------------------

type Handle = Rc<Node>;

/// Deepest element nesting kept from a page. Every DOM pass below
/// recurses once per level; real pages nest a few dozen levels.
const MAX_NESTING: usize = 256;

fn parse_document(html: &str) -> RcDom {
    use html5ever::parse_document;
    use html5ever::tendril::TendrilSink;
    let dom = parse_document(RcDom::default(), Default::default()).one(html);
    crate::html_to_md::prune_deep_nesting(&dom.document, MAX_NESTING);
    dom
}

fn element_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

fn is_element(node: &Handle) -> bool {
    matches!(node.data, NodeData::Element { .. })
}

fn children_of(node: &Handle) -> Vec<Handle> {
    node.children.borrow().clone()
}

fn matches_any(node: &Handle, names: &[&str]) -> bool {
    element_name(node).is_some_and(|name| names.contains(&name.as_str()))
}

/// Depth-first search for the first element with one of the given names.
fn find_first(node: &Handle, names: &[&str]) -> Option<Handle> {
    if is_element(node) && matches_any(node, names) {
        return Some(node.clone());
    }
    for child in children_of(node) {
        if let Some(found) = find_first(&child, names) {
            return Some(found);
        }
    }
    None
}

fn get_attr(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attr in attrs.borrow().iter() {
            if attr.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(attr.value.to_string());
            }
        }
    }
    None
}

fn set_attr(node: &Handle, name: &str, value: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        let mut attrs = attrs.borrow_mut();
        for attr in attrs.iter_mut() {
            if attr.name.local.to_string().eq_ignore_ascii_case(name) {
                attr.value = value.to_string().into();
                return;
            }
        }
        attrs.push(html_attribute(name, value));
    }
}

/// The reference's `fixDocumentUrls`: Windows-style separators in
/// `src`/`href` values become forward slashes (unless the value is already
/// an absolute `file:///` URL, where the backslash may be significant).
fn fix_document_urls(node: &Handle) {
    if is_element(node) {
        for attribute in ["src", "href"] {
            if let Some(value) = get_attr(node, attribute) {
                if !value.starts_with("file:///") && value.contains('\\') {
                    set_attr(node, attribute, &value.replace('\\', "/"));
                }
            }
        }
    }
    for child in children_of(node) {
        fix_document_urls(&child);
    }
}

/// All text beneath a node, whitespace runs collapsed, trimmed.
fn normalized_text(node: &Handle) -> String {
    let mut raw = String::new();
    collect_text(node, &mut raw);
    collapse_whitespace(&raw)
}

fn collect_text(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { name, .. } => {
            // <br> and siblings contribute nothing to a heading/title.
            let _ = name;
            for child in children_of(node) {
                collect_text(&child, out);
            }
        }
        _ => {}
    }
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
        }
    }
    out
}

/// HTML void elements (no closing tag) — the serializer must not emit one.
fn is_void_tag(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

// ---------------------------------------------------------------------------
// Body cleanup (the structural stand-in for main-content extraction).
// ---------------------------------------------------------------------------

const NOISE_TAGS: [&str; 9] = [
    "nav", "header", "footer", "aside", "script", "style", "template", "noscript", "form",
];

/// The reference's `usable` test for an extraction result: some text, or
/// an element that carries content without text.
fn is_usable_extraction(root: &Handle) -> bool {
    !normalized_text(root).is_empty()
        || find_first(
            root,
            &["img", "audio", "video", "iframe", "table", "pre", "hr"],
        )
        .is_some()
}

/// The page's article when it has exactly one (articles inside it aside). A
/// page of several, a blog archive or a chat export, is all content.
fn single_article(root: &Handle) -> Option<Handle> {
    let mut articles = Vec::new();
    collect_outermost(root, &["article"], &mut articles);
    match articles.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}

/// Drop the site-chrome elements from the whole subtree.
fn remove_noise(node: &Handle) {
    let kept: Vec<Handle> = children_of(node)
        .into_iter()
        .filter(|child| !matches_any(child, &NOISE_TAGS))
        .collect();
    *node.children.borrow_mut() = kept;
    for child in children_of(node) {
        if is_element(&child) {
            remove_noise(&child);
        }
    }
}

/// Drop `h1` headings whose text duplicates the page title (only when the
/// title came from the `<title>` tag, so a heading-derived title never
/// deletes the heading it came from).
fn drop_duplicate_title_heading(node: &Handle, title: &str, title_from_tag: bool) {
    if !title_from_tag || title.trim().is_empty() {
        return;
    }
    let wanted = collapse_whitespace(title);
    drop_duplicate_title_heading_inner(node, &wanted);
}

fn drop_duplicate_title_heading_inner(node: &Handle, wanted: &str) {
    let mut rebuilt = Vec::with_capacity(children_of(node).len());
    for child in children_of(node) {
        if matches_any(&child, &["h1"]) && normalized_text(&child) == wanted {
            continue;
        }
        if is_element(&child) {
            drop_duplicate_title_heading_inner(&child, wanted);
        }
        rebuilt.push(child);
    }
    *node.children.borrow_mut() = rebuilt;
}

/// Demote every remaining `h1` to `h2`, so the note's own title stays the
/// only H1 (the reference's `standardize` pass).
fn demote_h1_headings(node: &Handle) {
    let mut rebuilt = Vec::with_capacity(children_of(node).len());
    for child in children_of(node) {
        if matches_any(&child, &["h1"]) {
            rebuilt.push(rebuild_element(&child, "h2"));
            continue;
        }
        if is_element(&child) {
            demote_h1_headings(&child);
        }
        rebuilt.push(child);
    }
    *node.children.borrow_mut() = rebuilt;
}

/// A copy of an element with a new tag name, keeping its attributes and
/// children (rcdom nodes cannot be renamed in place through shared refs).
fn rebuild_element(node: &Handle, new_name: &str) -> Handle {
    let (attrs, children) = match &node.data {
        NodeData::Element { attrs, .. } => (
            attrs.borrow().clone(),
            std::mem::take(&mut *node.children.borrow_mut()),
        ),
        _ => (Vec::new(), std::mem::take(&mut *node.children.borrow_mut())),
    };
    let rebuilt = Node::new(NodeData::Element {
        name: QualName::new(None, Namespace::from(""), LocalName::from(new_name)),
        attrs: RefCell::new(attrs),
        template_contents: RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    });
    *rebuilt.children.borrow_mut() = children;
    rebuilt
}

// ---------------------------------------------------------------------------
// Media attachment pass.
// ---------------------------------------------------------------------------

struct MediaState {
    /// Distinct raw source values already decided (`?` mirrors the
    /// reference's `seen` map).
    seen: HashMap<String, Option<String>>,
    attachments: Vec<(String, String)>,
    skipped: Vec<String>,
}

/// Walk the content, resolving every `img`/`audio`/`video` source through
/// the attachment resolver. Rewritten images keep their element (with the
/// new vault path in `src`); `audio`/`video` are replaced by images so
/// they convert as `![](...)` embeds, mirroring the reference.
fn process_media(
    node: &Handle,
    resolve: &mut dyn FnMut(&str, &str) -> Option<String>,
    state: &mut MediaState,
) {
    let mut rebuilt = Vec::with_capacity(children_of(node).len());
    for child in children_of(node) {
        let name = element_name(&child).unwrap_or_default();
        match name.as_str() {
            "img" | "audio" | "video" => {
                // The first source that resolves, as a browser takes the
                // first it can play.
                let decision = media_sources(&child, &name)
                    .iter()
                    .find_map(|src| resolve_source(src, &name, resolve, state));
                match decision {
                    Some(path) => {
                        if name == "img" {
                            set_attr(&child, "src", &path);
                            rebuilt.push(child);
                        } else {
                            rebuilt.push(image_element(&path, &get_attr(&child, "alt")));
                        }
                    }
                    None => {
                        // Left as-is; keep its fallback children too.
                        if is_element(&child) {
                            process_media(&child, resolve, state);
                        }
                        rebuilt.push(child);
                    }
                }
            }
            _ => {
                if is_element(&child) {
                    process_media(&child, resolve, state);
                }
                rebuilt.push(child);
            }
        }
    }
    *node.children.borrow_mut() = rebuilt;
}

/// Where a media element says its file is: its own `src`, else the
/// `<source>` elements of an `<audio>` or `<video>`.
fn media_sources(node: &Handle, name: &str) -> Vec<String> {
    let own = get_attr(node, "src").unwrap_or_default();
    if !own.is_empty() {
        return vec![own];
    }
    if name == "img" {
        return Vec::new();
    }
    let mut sources = Vec::new();
    collect_outermost(node, &["source"], &mut sources);
    sources
        .iter()
        .filter_map(|source| get_attr(source, "src"))
        .filter(|src| !src.is_empty())
        .collect()
}

/// Ask the resolver for one source, once per distinct value.
fn resolve_source(
    src: &str,
    name: &str,
    resolve: &mut dyn FnMut(&str, &str) -> Option<String>,
    state: &mut MediaState,
) -> Option<String> {
    if src.starts_with("data:") {
        // Not kept in `state`: remembering megabytes of base64 per image
        // would double a large page's memory.
        return resolve(src, name);
    }
    if let Some(cached) = state.seen.get(src) {
        return cached.clone();
    }
    let fresh = resolve(src, name);
    state.seen.insert(src.to_string(), fresh.clone());
    match &fresh {
        Some(path) => state.attachments.push((src.to_string(), path.clone())),
        None => state.skipped.push(src.to_string()),
    }
    fresh
}

/// An HTML-namespaced attribute from local name and value.
fn html_attribute(name: &str, value: &str) -> Attribute {
    Attribute {
        name: QualName::new(None, Namespace::from(""), LocalName::from(name)),
        value: value.to_string().into(),
    }
}

/// A new `<img src alt>` node.
fn image_element(src: &str, alt: &Option<String>) -> Handle {
    let mut attrs = vec![html_attribute("src", src)];
    if let Some(alt) = alt.as_deref().filter(|a| !a.is_empty()) {
        attrs.push(html_attribute("alt", alt));
    }
    Node::new(NodeData::Element {
        name: QualName::new(None, Namespace::from(""), LocalName::from("img")),
        attrs: RefCell::new(attrs),
        template_contents: RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    })
}

// ---------------------------------------------------------------------------
// Serialization back to HTML for the markdown converter.
// ---------------------------------------------------------------------------

/// Serialize a subtree as HTML (the converter re-parses it).
fn serialize(node: &Handle) -> String {
    let mut out = String::new();
    serialize_into(node, &mut out);
    out
}

fn serialize_into(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Element { name, attrs, .. } => {
            let tag = name.local.to_string();
            out.push('<');
            out.push_str(&tag);
            for attr in attrs.borrow().iter() {
                out.push(' ');
                out.push_str(&attr.name.local);
                out.push_str("=\"");
                escape_into(out, &attr.value, true);
                out.push('"');
            }
            out.push('>');
            if !is_void_tag(&tag) {
                for child in children_of(node) {
                    serialize_into(&child, out);
                }
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
        }
        NodeData::Text { contents } => escape_into(out, &contents.borrow(), false),
        _ => {}
    }
}

fn escape_into(out: &mut String, text: &str, attribute: bool) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}
