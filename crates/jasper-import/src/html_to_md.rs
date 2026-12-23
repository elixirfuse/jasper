//! HTML → Markdown conversion (port of the reference importer's
//! Turndown-based converter, reimplemented over html5ever).
//!
//! Every rich-HTML source (ENEX notes, HTML exports, Notion pages) funnels
//! through [`html_to_markdown`]. The converter mirrors Turndown's two-phase
//! model: a DOM whitespace collapse (interword runs become one space, spaces
//! at block edges die) followed by block and inline rules — headings,
//! paragraphs, hard breaks, hr, nested blockquotes, fenced code with language
//! detection, GFM tables, nested lists with task items, emphasis, inline
//! code, links and images, plus the Evernote-specific tags (`en-note`,
//! `en-todo`, `en-media`, `en-crypt`, style-driven code blocks and task
//! groups) that later importers build on.
//!
//! Sectioned implementation:
//! 1. options + entry points
//! 2. parsing + DOM helpers
//! 3. inline engine (whitespace collapse + Turndown text escaping)
//! 4. block engine (block separation + loose-paragraph flush)
//! 5. element rules: blocks
//! 6. element rules: lists and task items
//! 7. element rules: tables
//! 8. Evernote rules (en-media, en-crypt, div code blocks, task groups)
//! 9. raw-text helpers and final post-processing

use crate::mime::extension_for_mime;
use markup5ever_rcdom::{Node, NodeData, RcDom};
use std::collections::HashMap;
use std::rc::Rc;

/// Recursion guard. HTML deeper than this degrades to flattened text (images
/// and link targets kept, see `deep_inline`) instead of overflowing the
/// stack on adversarial input. Real saved pages and web clips nest 40-70
/// wrappers deep, so 64 flattened ordinary documents; 256 still fits a
/// 2 MiB worker stack in a debug build (pinned by the hostile tests).
const MAX_DEPTH: usize = 256;

// ===========================================================================
// 1. Options + entry points
// ===========================================================================

/// Rewrites `<img src>` / `<a href>` values before emission (attachment
/// path remapping).
pub type UrlRewriter = dyn Fn(&str) -> String + Send + Sync;
/// Maps an `en-media` attachment `(hash, mime_type)` to the vault file name
/// it should link to.
pub type MediaMapper = dyn Fn(&str, &str) -> Option<String> + Send + Sync;

/// Options for the conversion.
#[derive(Default)]
pub struct HtmlToMarkdownOptions {
    /// Rewrite `<img src>` / `<a href>` values through this closure before
    /// emitting (used to redirect attachments to their new vault paths).
    pub url_rewriter: Option<Box<UrlRewriter>>,
    /// Heading anchor style: `setext` (underline) when true, ATX (`#`)
    /// otherwise. Default ATX.
    pub setext_headings: bool,
    /// Map an `en-media` attachment `(hash, mime_type)` to the vault file
    /// name it should link to. Returning `None` falls back to the default
    /// `hash.<ext>` naming (with `url_rewriter` still applied). Without a
    /// mapper, `en-media` renders `hash.<ext>` names directly.
    pub media_mapper: Option<Box<MediaMapper>>,
}

impl HtmlToMarkdownOptions {
    /// The default option set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Attach a URL rewriter (attachment path remapping).
    pub fn with_rewriter(mut self, f: impl Fn(&str) -> String + Send + Sync + 'static) -> Self {
        self.url_rewriter = Some(Box::new(f));
        self
    }

    /// Attach an `en-media` hash → vault file mapper.
    pub fn with_media_mapper(
        mut self,
        f: impl Fn(&str, &str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.media_mapper = Some(Box::new(f));
        self
    }
}

/// Convert an HTML document fragment to markdown.
pub fn html_to_markdown(html: &str) -> String {
    html_to_markdown_with_options(html, &HtmlToMarkdownOptions::default())
}

/// Convert an HTML document fragment to markdown with options.
pub fn html_to_markdown_with_options(html: &str, opts: &HtmlToMarkdownOptions) -> String {
    let dom = parse_html(&expand_self_closing_tags(html));
    let root = body_of(&dom);
    let converter = Converter {
        opts,
        block_content: index_block_content(&root),
    };
    let mut out = converter.render_blocks(&root, 1);
    let markdown = postprocess(std::mem::take(&mut out));
    restore_intra_word_escaped_underscores(&markdown)
}

/// Pre-parse size cap before invoking html5ever.
pub(crate) const MAX_HTML_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// Pre-parse nesting cap to prevent html5ever O(n^2) tree-builder CPU DoS.
pub(crate) const MAX_HTML_PREPARSE_NESTING: usize = 4096;

/// Whether [`html_to_markdown_with_options`] will fall back to plain text for
/// this input: over the size cap, or nested too deeply. Callers that own a
/// log use it to say so. This is a linear-time over-approximation of block-element nesting depth before
/// calling html5ever (which does O(depth) scope checks on block tags).
pub(crate) fn exceeds_html_limits(html: &str) -> bool {
    if html.len() > MAX_HTML_INPUT_BYTES {
        return true;
    }
    let bytes = html.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while let Some(off) = bytes[i..].iter().position(|&b| b == b'<') {
        i += off;
        let rest = &bytes[i..];
        if rest.starts_with(b"<!--") {
            i = match rest.windows(3).position(|w| w == b"-->") {
                Some(end) => i + end + 3,
                None => break,
            };
            continue;
        }
        if rest.starts_with(b"</") {
            depth = depth.saturating_sub(1);
            i += 2;
            continue;
        }
        if rest.get(1).is_some_and(|b| b.is_ascii_alphabetic()) {
            let name_start = i + 1;
            let mut name_end = name_start;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'-')
            {
                name_end += 1;
            }
            let tag = &bytes[name_start..name_end];
            let is_block = matches!(
                tag,
                b"div"
                    | b"blockquote"
                    | b"ul"
                    | b"ol"
                    | b"table"
                    | b"section"
                    | b"article"
                    | b"main"
                    | b"header"
                    | b"footer"
                    | b"nav"
                    | b"aside"
                    | b"form"
                    | b"fieldset"
                    | b"details"
                    | b"dialog"
                    | b"DIV"
                    | b"BLOCKQUOTE"
                    | b"UL"
                    | b"OL"
                    | b"TABLE"
                    | b"SECTION"
                    | b"ARTICLE"
                    | b"MAIN"
                    | b"HEADER"
                    | b"FOOTER"
                    | b"NAV"
                    | b"ASIDE"
                    | b"FORM"
                    | b"FIELDSET"
                    | b"DETAILS"
                    | b"DIALOG"
            );
            let close_pos = bytes[name_end..].iter().position(|&b| b == b'>');
            let self_closing = close_pos
                .and_then(|p| bytes.get(name_end + p - 1))
                .is_some_and(|&b| b == b'/');
            if is_block && !self_closing {
                depth += 1;
                if depth > MAX_HTML_PREPARSE_NESTING {
                    return true;
                }
            }
            i = match close_pos {
                Some(p) => name_end + p + 1,
                None => break,
            };
            continue;
        }
        i += 1;
    }
    false
}

/// Linear-time tag stripper used as a safe fallback when HTML exceeds
/// [`MAX_HTML_INPUT_BYTES`] or [`MAX_HTML_PREPARSE_NESTING`].
fn strip_tags_linear(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(64 * 1024));
    let mut in_tag = false;
    for ch in html.chars() {
        if ch == '<' {
            in_tag = true;
        } else if ch == '>' {
            in_tag = false;
        } else if !in_tag {
            out.push(ch);
        }
    }
    out
}

fn parse_html(html: &str) -> RcDom {
    use html5ever::parse_document;
    use html5ever::tendril::TendrilSink;
    if exceeds_html_limits(html) {
        let plain = strip_tags_linear(html);
        return parse_document(RcDom::default(), Default::default()).one(plain.as_str());
    }
    parse_document(RcDom::default(), Default::default()).one(html)
}

/// XHTML-style self-closing tags for non-void elements (`<en-todo/>`,
/// `<en-media/>`, `<div/>`, `<a/>`) are a parse error the HTML tree builder
/// ignores: the slash is dropped and the element stays open, swallowing the
/// rest of the note as its children. The reference converter rewrites the
/// two tags its exports contained (`<a/>`, `<div/>`) before parsing; this is
/// the same fix generalized to every non-void element: `/>` becomes an
/// explicit open/close pair.
fn expand_self_closing_tags(html: &str) -> String {
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len() + 16);
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            let len = utf8_seq_len(bytes[i]);
            let end = (i + len).min(bytes.len());
            out.push_str(&html[i..end]);
            i = end;
            continue;
        }
        let rest = &html[i..];
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(end) => {
                    out.push_str(&rest[..end + 3]);
                    i += end + 3;
                }
                None => {
                    out.push_str(rest);
                    break;
                }
            }
            continue;
        }
        if rest.starts_with("<!") || rest.starts_with("<?") {
            // Doctype / processing instruction: copy through to `>`.
            match bytes[i..].iter().position(|&b| b == b'>') {
                Some(end) => {
                    out.push_str(&rest[..end + 1]);
                    i += end + 1;
                }
                None => {
                    out.push_str(rest);
                    break;
                }
            }
            continue;
        }
        // Tag name.
        let mut j = i + 1;
        let is_close = j < bytes.len() && bytes[j] == b'/';
        if is_close {
            j += 1;
        }
        let name_start = j;
        while j < bytes.len()
            && (bytes[j].is_ascii_alphanumeric() || matches!(bytes[j], b'-' | b'_' | b':'))
        {
            j += 1;
        }
        if j == name_start {
            // Not a tag (`<3`, stray `<`): copy the `<` literally.
            out.push('<');
            i += 1;
            continue;
        }
        let name = html[name_start..j].to_ascii_lowercase();
        // Scan to `>` respecting quoted attribute values.
        let mut k = j;
        let mut quote: Option<u8> = None;
        while k < bytes.len() {
            let b = bytes[k];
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
                        break;
                    }
                }
            }
            k += 1;
        }
        if k >= bytes.len() {
            out.push_str(rest);
            break;
        }
        let self_closing = !is_close && k > i && bytes[k - 1] == b'/';
        if self_closing && !is_void_tag(&name) {
            out.push_str(&html[i..k - 1]);
            out.push('>');
            out.push_str("</");
            out.push_str(&name);
            out.push('>');
        } else {
            out.push_str(&html[i..k + 1]);
        }
        i = k + 1;
    }
    out
}

fn utf8_seq_len(first_byte: u8) -> usize {
    match first_byte {
        0x00..=0x7f => 1,
        _ => {
            let mut n = 0usize;
            let mut mask = 0x80u8;
            while first_byte & mask != 0 && n < 4 {
                n += 1;
                mask >>= 1;
            }
            n.max(1)
        }
    }
}

/// HTML void elements (no end tag) — the ones a trailing `/` is legal on.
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

/// The converter descends through `html`/`head`/`body` and renders the body's
/// children as the note body (Evernote's `en-note` is handled as a
/// transparent block container further down).
fn body_of(dom: &RcDom) -> Rc<Node> {
    let doc_children: Vec<Rc<Node>> = dom.document.children.borrow().clone();
    for html in doc_children {
        let html_children: Vec<Rc<Node>> = html.children.borrow().clone();
        for child in html_children {
            if element_name(&child).as_deref() == Some("body") {
                return child;
            }
        }
    }
    dom.document.clone()
}

// ===========================================================================
// 2. DOM helpers
// ===========================================================================

fn element_name(node: &Node) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

fn children_of(node: &Rc<Node>) -> Vec<Rc<Node>> {
    node.children.borrow().clone()
}

/// Drop everything nested deeper than `max_depth` below `root`, walking
/// with an explicit stack so the check itself cannot overflow; rcdom tears
/// the detached subtrees down iteratively. html5ever builds trees of any
/// depth, so an importer whose DOM passes recurse per level calls this
/// right after parsing: a page of 100k nested `<span>`s otherwise aborts
/// the process.
pub(crate) fn prune_deep_nesting(root: &Rc<Node>, max_depth: usize) {
    let mut stack: Vec<(Rc<Node>, usize)> = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth >= max_depth {
            node.children.borrow_mut().clear();
            continue;
        }
        for child in node.children.borrow().iter() {
            stack.push((child.clone(), depth + 1));
        }
    }
}

fn element_children_of(node: &Rc<Node>) -> Vec<Rc<Node>> {
    children_of(node)
        .into_iter()
        .filter(|c| matches!(c.data, NodeData::Element { .. }))
        .collect()
}

fn attr(node: &Node, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attr in attrs.borrow().iter() {
            if attr.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(attr.value.to_string());
            }
        }
    }
    None
}

/// Attribute value with the reference's `cleanAttribute` normalization
/// (runs of newlines + whitespace collapse to a single newline).
fn clean_attr(node: &Node, name: &str) -> String {
    let raw = attr(node, name).unwrap_or_default();
    let mut out = String::with_capacity(raw.len());
    let mut newline_pending = false;
    for c in raw.chars() {
        if c == '\n' {
            newline_pending = true;
        } else if c.is_whitespace() && newline_pending {
            // swallowed: trailing whitespace after a newline
        } else {
            if newline_pending {
                out.push('\n');
                newline_pending = false;
            }
            out.push(c);
        }
    }
    if newline_pending {
        out.push('\n');
    }
    out
}

/// Turndown's block-level element set (lowercased), extended with the
/// Evernote containers that act as block roots.
fn is_block_tag(name: &str) -> bool {
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "audio"
            | "blockquote"
            | "body"
            | "canvas"
            | "caption"
            | "center"
            | "colgroup"
            | "dd"
            | "details"
            | "dir"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "frameset"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hgroup"
            | "hr"
            | "html"
            | "isindex"
            | "li"
            | "main"
            | "menu"
            | "nav"
            | "noframes"
            | "noscript"
            | "ol"
            | "output"
            | "p"
            | "pre"
            | "section"
            | "summary"
            | "table"
            | "tbody"
            | "td"
            | "tfoot"
            | "th"
            | "thead"
            | "tr"
            | "ul"
            | "en-note"
            | "en-crypt"
    )
}

/// Elements that never carry note content; dropped wherever they appear.
/// `noscript` parses as raw text, so rendering it printed its markup.
fn is_dropped_tag(name: &str) -> bool {
    matches!(
        name,
        "script" | "style" | "template" | "head" | "title" | "meta" | "link" | "noscript"
    )
}

/// Whether an element ends the line it sits in. Unlike [`is_block_tag`]
/// (Turndown's list) this leaves out what a browser lays out inline.
fn breaks_line(name: &str) -> bool {
    is_block_tag(name) && !matches!(name, "audio" | "canvas" | "output" | "noscript")
}

/// Block elements whose Markdown form cannot sit inside emphasis markers.
fn is_structural_block(node: &Node, name: &str) -> bool {
    match name {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "li" | "table" | "pre"
        | "blockquote" | "hr" | "en-crypt" => true,
        "div" => attr(node, "style").is_some_and(|style| {
            style.contains("-en-codeblock:true") || style.contains("--en-task-group:true")
        }),
        _ => false,
    }
}

/// Paragraphs, divs and inline elements below `root` that contain block elements,
/// mapped to whether one of those is structural. Built in one pass: looking
/// for blocks below every element while rendering would rescan each subtree
/// once per level. An ancestor already marked ends the walk up, so each
/// element is marked at most twice.
fn index_block_content(root: &Rc<Node>) -> HashMap<*const Node, bool> {
    struct Open {
        node: Rc<Node>,
        next_child: usize,
        /// 0 unmarked, 1 holds a block, 2 holds a structural one.
        mark: u8,
    }
    let mut found = HashMap::new();
    let mut path = vec![Open {
        node: root.clone(),
        next_child: 0,
        mark: 0,
    }];
    while let Some(top) = path.last_mut() {
        let child = top.node.children.borrow().get(top.next_child).cloned();
        top.next_child += 1;
        let Some(child) = child else {
            if let Some(done) = path.pop() {
                let name = element_name(&done.node).unwrap_or_default();
                if done.mark > 0 && (matches!(name.as_str(), "p" | "div") || !is_block_tag(&name)) {
                    found.insert(Rc::as_ptr(&done.node), done.mark == 2);
                }
            }
            continue;
        };
        let Some(name) = element_name(&child) else {
            continue;
        };
        if breaks_line(&name) {
            let mark = if is_structural_block(&child, &name) {
                2
            } else {
                1
            };
            for open in path.iter_mut().rev() {
                if open.mark >= mark {
                    break;
                }
                open.mark = mark;
            }
        }
        path.push(Open {
            node: child,
            next_child: 0,
            mark: 0,
        });
    }
    found
}

struct Converter<'a> {
    opts: &'a HtmlToMarkdownOptions,
    /// See [`index_block_content`].
    block_content: HashMap<*const Node, bool>,
}

impl<'a> Converter<'a> {
    fn rewrite_url(&self, url: &str) -> String {
        match &self.opts.url_rewriter {
            Some(f) => f(url),
            None => url.to_string(),
        }
    }
}

// ===========================================================================
// 3. Inline engine — whitespace collapse + Turndown text escaping
// ===========================================================================

/// Accumulates inline markdown with browser-style whitespace processing:
/// interword whitespace runs collapse to one space, spaces at the edges of
/// the run (or right after a hard break) are dropped, and emphasis markers
/// stay glued to neighboring words. This mirrors the DOM whitespace collapse
/// the reference converter performs before applying its rules.
#[derive(Default)]
struct InlineBuf {
    buf: String,
    pending_space: bool,
    at_line_start: bool,
    /// A space or block boundary came before any content. Nothing is
    /// emitted for it here, but an element wrapped in markers passes it on.
    leading: Edge,
    /// The content must stay on one line (headings, link text): block
    /// boundaries become spaces.
    one_line: bool,
    /// Emphasis already open around this content (`BOLD`...). Repeating it
    /// adds nothing, and a second `==` pair would print as literal `====`.
    active: u8,
}

/// What separates a run of inline content from its neighbor.
#[derive(Default)]
struct Edge {
    space: bool,
    /// Hard breaks (`<br>`).
    breaks: usize,
    /// The edge of a block element: a new line, unless already at one.
    boundary: bool,
}

/// An element's inline content with the whitespace at its edges split off:
/// `**Name: **John` is not emphasis, so that whitespace goes outside the
/// markers.
struct InlineRun {
    leading: Edge,
    text: String,
    trailing: Edge,
}

impl InlineBuf {
    fn new() -> Self {
        Self {
            at_line_start: true,
            ..Self::default()
        }
    }

    /// An empty buffer for content that will be placed into this one.
    fn nested(&self) -> Self {
        Self {
            one_line: self.one_line,
            active: self.active,
            ..Self::new()
        }
    }

    fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Whether this holds a checkbox and no text yet. Brackets in text are
    /// escaped, so only a real checkbox matches.
    fn is_task_box(&self) -> bool {
        matches!(self.buf.trim(), "[ ]" | "[x]" | "- [ ]" | "- [x]")
    }

    fn finish(self) -> String {
        self.buf
    }

    fn into_run(self) -> InlineRun {
        let text = self.buf.trim();
        // Edge whitespace in `buf` holds the hard breaks; a collapsed space
        // is only recorded in the flags.
        let start = self.buf.len() - self.buf.trim_start().len();
        let (before, after) = if text.is_empty() {
            (self.buf.as_str(), "")
        } else {
            (&self.buf[..start], &self.buf[start + text.len()..])
        };
        let breaks = |edge: &str| edge.matches('\n').count();
        let mut leading = self.leading;
        leading.breaks = breaks(before);
        let trailing = Edge {
            space: self.pending_space || !after.is_empty(),
            breaks: breaks(after),
            boundary: false,
        };
        InlineRun {
            leading,
            text: text.to_string(),
            trailing,
        }
    }

    /// Place a run between `open` and `close`, its edge whitespace outside.
    fn push_run(&mut self, open: &str, run: &InlineRun, close: &str) {
        self.push_edge(&run.leading);
        if !(run.text.is_empty() && open.is_empty()) {
            self.push_raw(open);
            self.buf.push_str(&run.text);
            self.at_line_start = false;
            self.push_raw(close);
        }
        self.push_edge(&run.trailing);
    }

    fn push_edge(&mut self, edge: &Edge) {
        if edge.boundary {
            self.block_boundary();
        }
        for _ in 0..edge.breaks {
            self.push_hard_break();
        }
        if edge.space && edge.breaks == 0 {
            self.pending_space = true;
        }
    }

    /// The edge of a block element met in inline context: its content goes
    /// on a line of its own.
    fn block_boundary(&mut self) {
        if self.one_line {
            self.pending_space = true;
        } else if self.buf.is_empty() {
            self.leading.boundary = true;
        } else if !self.at_line_start {
            // A space before the break would only pad it.
            self.pending_space = false;
            self.push_hard_break();
        }
    }

    /// Emit one collapsed text node: whitespace runs become a single space
    /// (deferred so edge whitespace dies), words are escaped like the
    /// reference's text-node rule.
    fn push_text(&mut self, raw: &str) {
        let mut word = String::new();
        for c in raw.chars() {
            if c.is_whitespace() || c == '\u{a0}' {
                if !word.is_empty() {
                    self.emit_word(&mut word, true);
                } else {
                    // Leading whitespace of this text node: only survives if
                    // content follows.
                    self.pending_space = true;
                }
            } else {
                word.push(c);
            }
        }
        self.emit_word(&mut word, false);
    }

    fn emit_word(&mut self, word: &mut String, space_after: bool) {
        if word.is_empty() {
            return;
        }
        // A deferred space will precede this word, so it is not at line start.
        let line_start = self.at_line_start_emitted() && !self.pending_space;
        self.flush_space();
        let escaped = escape_word(word, line_start, space_after);
        self.buf.push_str(&escaped);
        self.at_line_start = false;
        word.clear();
        if space_after {
            self.pending_space = true;
        }
    }

    /// Whether the next emitted character would start an output line.
    fn at_line_start_emitted(&self) -> bool {
        self.buf.is_empty() || self.buf.ends_with('\n')
    }

    /// Flush a deferred interword space, if one can legally appear here.
    fn flush_space(&mut self) {
        if self.pending_space {
            if self.buf.is_empty() {
                self.leading.space = true;
            } else if !self.at_line_start && !self.buf.ends_with(' ') {
                self.buf.push(' ');
            }
        }
        self.pending_space = false;
    }

    /// Emit literal markdown (markers, link brackets, media embeds). A
    /// deferred interword space is flushed first so `foo <b>bar</b>` stays
    /// `foo **bar**` while `foo<b>bar</b>` stays glued.
    fn push_raw(&mut self, s: &str) {
        self.flush_space();
        self.buf.push_str(s);
        self.at_line_start = s.ends_with('\n');
    }

    /// Hard line break: two trailing spaces inside a paragraph, a bare
    /// newline when there is nothing on the line yet.
    fn push_hard_break(&mut self) {
        if self.at_line_start {
            self.push_raw("\n");
        } else {
            self.push_raw("  \n");
        }
    }
}

/// Turndown's `escapeMarkdown` for text content. Bracket/backtick-style
/// escapes apply anywhere; the line-shaped escapes (`-`, `>`, `=`, `+ `,
/// `~~~`, `# `, `1. `) only fire when the word actually starts an output
/// line, which is strictly more accurate than the reference's per-text-node
/// `^` anchoring.
fn escape_word(word: &str, line_start: bool, space_after: bool) -> String {
    let mut s = String::with_capacity(word.len() + 8);
    for c in word.chars() {
        match c {
            '\\' => s.push_str("\\\\"),
            '*' => s.push_str("\\*"),
            '`' => s.push_str("\\`"),
            '_' => s.push_str("\\_"),
            '[' => s.push_str("\\["),
            ']' => s.push_str("\\]"),
            _ => s.push(c),
        }
    }
    if !line_start {
        return s;
    }
    let first = s.chars().next();
    let all_hash = !s.is_empty() && s.chars().all(|c| c == '#');
    let hash_count = s.chars().filter(|c| *c == '#').count();
    match first {
        Some('-' | '>' | '=') => format!("\\{s}"),
        Some('+') if space_after => format!("\\{s}"),
        Some('~') if s.starts_with("~~~") => format!("\\{s}"),
        Some('#') if all_hash && hash_count <= 6 && space_after => format!("\\{s}"),
        Some(c) if c.is_ascii_digit() && space_after => {
            // "^(\d+)\. " — only an ordered-list lookalike is escaped
            let digits_end = s.bytes().position(|b| !b.is_ascii_digit());
            if digits_end == Some(s.len() - 1) && s.ends_with('.') && digits_end != Some(0) {
                let dot = s.len() - 1;
                format!("{}\\{}", &s[..dot], &s[dot..])
            } else {
                s
            }
        }
        _ => s,
    }
}

/// The reference pipeline escapes intra-word underscores (Turndown does it
/// unconditionally) and then restores them afterwards, so `some_name` does
/// not import as `some\_name`. Mirror both halves.
fn restore_intra_word_escaped_underscores(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() && chars[i + 1] == '_' {
            let prev_alnum = i > 0 && chars[i - 1].is_alphanumeric();
            let next_alnum = i + 2 < chars.len() && chars[i + 2].is_alphanumeric();
            if prev_alnum && next_alnum {
                out.push('_');
                i += 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

// ===========================================================================
// 4. Block engine
// ===========================================================================

impl<'a> Converter<'a> {
    /// Render an element's children in block mode: block-level children push
    /// separated blocks; loose inline content between them accumulates into
    /// implicit paragraphs, matching how the reference joins replacements.
    fn render_blocks(&self, parent: &Rc<Node>, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return self.deep_text(parent);
        }
        let mut out = String::new();
        let mut para = InlineBuf::new();
        for child in children_of(parent) {
            self.walk_flow(&child, depth, false, &mut para, &mut out);
        }
        self.flush_paragraph(&mut para, &mut out);
        out
    }

    /// One child in block mode: a block ends the current paragraph,
    /// inline content joins it, and an inline element around blocks is
    /// looked through so those blocks keep their form.
    fn walk_flow(
        &self,
        node: &Rc<Node>,
        depth: usize,
        in_li: bool,
        para: &mut InlineBuf,
        out: &mut String,
    ) {
        match element_name(node).as_deref() {
            Some(n) if is_dropped_tag(n) => {}
            // The text of a checkbox is often in a block beside it. On a
            // line of its own it would leave the box with no task.
            Some(n) if para.is_task_box() && self.is_plain_text_block(n, node) => {
                let mut text = String::new();
                self.walk_block(node, depth, &mut text);
                let text = text.trim();
                if !text.is_empty() {
                    let task = std::mem::replace(para, InlineBuf::new()).finish();
                    push_block(out, &format!("{} {text}", task.trim_end()));
                }
            }
            Some(n) if is_block_tag(n) => {
                self.flush_paragraph(para, out);
                self.walk_block(node, depth, out);
            }
            Some(n) if depth <= MAX_DEPTH && self.is_block_wrapper(n, node) => {
                for child in children_of(node) {
                    self.walk_flow(&child, depth + 1, in_li, para, out);
                }
            }
            _ => self.walk_inline(node, depth + 1, in_li, para),
        }
    }

    /// A `<p>` or `<div>` with nothing in it that needs lines of its own.
    fn is_plain_text_block(&self, name: &str, node: &Rc<Node>) -> bool {
        matches!(name, "p" | "div")
            && !is_structural_block(node, name)
            && self.block_content.get(&Rc::as_ptr(node)) != Some(&true)
    }

    /// Whether an inline element holds blocks that should be rendered as
    /// blocks. A link stays inline to keep its target, and emphasis does as
    /// long as its content fits between markers.
    fn is_block_wrapper(&self, name: &str, node: &Rc<Node>) -> bool {
        let Some(&structural) = self.block_content.get(&Rc::as_ptr(node)) else {
            return false;
        };
        match name {
            "code" | "en-todo" | "en-media" => false,
            "a" => !has_link_target(&attr(node, "href").unwrap_or_default()),
            "strong" | "b" | "em" | "i" | "s" | "strike" | "del" | "mark" => structural,
            "span" => structural || span_emphasis(node) == 0,
            _ => true,
        }
    }

    fn flush_paragraph(&self, para: &mut InlineBuf, out: &mut String) {
        let text = std::mem::replace(para, InlineBuf::new()).finish();
        push_block(out, &text);
    }

    fn walk_block(&self, node: &Rc<Node>, depth: usize, out: &mut String) {
        if depth > MAX_DEPTH {
            let text = self.deep_text(node);
            push_block(out, &text);
            return;
        }
        let name = element_name(node).unwrap_or_default();
        match name.as_str() {
            n if is_dropped_tag(n) => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.render_heading(node, depth, out),
            "hr" => push_block(out, "---"),
            // Without a doctype the parser leaves a `<table>` in the `<p>`.
            "p" if self.block_content.contains_key(&Rc::as_ptr(node)) => {
                let inner = self.render_blocks(node, depth + 1);
                push_block(out, &inner);
            }
            "p" => {
                let content = self.render_inline_children(node, depth + 1, false);
                push_block(out, &content);
            }
            "br" => {
                // A stray <br> between blocks contributes nothing; interior
                // breaks are handled by the inline engine.
            }
            "blockquote" => self.render_blockquote(node, depth, out),
            "pre" => self.render_pre(node, out),
            "ul" | "ol" => {
                let list = self.render_list(node, depth + 1);
                push_block(out, &list);
            }
            "li" => {
                // A list item outside any list: render it as a bullet.
                let item = self.render_list_item(node, None, depth + 1);
                push_block(out, &item);
            }
            "table" => {
                for child in element_children_of(node) {
                    if element_name(&child).as_deref() == Some("caption") {
                        let caption = self.render_blocks(&child, depth + 1);
                        push_block(out, &caption);
                    }
                }
                let table = self.render_table(node, depth);
                push_block(out, &table);
            }
            "div" => self.render_div(node, depth, out),
            "en-crypt" => {
                let block = self.render_en_crypt(node);
                push_block(out, &block);
            }
            // Transparent block containers (including Evernote's `en-note`
            // body root): recurse into block mode.
            _ => {
                let inner = self.render_blocks(node, depth + 1);
                push_block(out, &inner);
            }
        }
    }

    fn render_div(&self, node: &Rc<Node>, depth: usize, out: &mut String) {
        let style = attr(node, "style").unwrap_or_default();
        if style.contains("--en-task-group:true") {
            let id = style_flag_value(&style, "--en-id:");
            push_block(out, &format!("<ENEX-EN-V10-TASK>{id}</ENEX-EN-V10-TASK>"));
            return;
        }
        if style.contains("-en-codeblock:true") {
            let code = raw_code_text(node, depth);
            let lang = code_language_from_style(&style);
            push_block(out, &fence_code(&code, &lang));
            return;
        }
        let inner = self.render_blocks(node, depth + 1);
        push_block(out, &inner);
    }

    fn render_heading(&self, node: &Rc<Node>, depth: usize, out: &mut String) {
        let name = element_name(node).unwrap_or_default();
        let level: usize = name[1..].parse().unwrap_or(1);
        let content = self.render_inline_children(node, depth + 1, true);
        if content.is_empty() {
            return;
        }
        if self.opts.setext_headings && level <= 2 {
            let marker = if level == 1 { '=' } else { '-' };
            let underline: String =
                std::iter::repeat_n(marker, content.chars().count().max(1)).collect();
            push_block(out, &format!("{content}\n{underline}"));
        } else {
            push_block(out, &format!("{} {}", "#".repeat(level), content));
        }
    }

    fn render_blockquote(&self, node: &Rc<Node>, depth: usize, out: &mut String) {
        let content = self.render_blocks(node, depth + 1);
        let content = content.trim_matches('\n');
        if content.trim().is_empty() {
            return;
        }
        let quoted = content
            .split('\n')
            .map(|line| {
                if line.trim().is_empty() {
                    ">".to_string()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        push_block(out, &quoted);
    }

    /// Inline content of an element, collapsed and trimmed (the inline
    /// whitespace model guarantees no edge spaces survive).
    fn render_inline_children(&self, node: &Rc<Node>, depth: usize, one_line: bool) -> String {
        if depth > MAX_DEPTH {
            return self.deep_text(node);
        }
        let mut buf = InlineBuf::new();
        buf.one_line = one_line;
        for child in children_of(node) {
            self.walk_inline(&child, depth, false, &mut buf);
        }
        buf.finish().trim().to_string()
    }

    /// Append a fenced code block with fence-length growth (code containing
    /// ``` bumps the fence past it), like the reference's fenced rule.
    fn fenced_code_block(&self, code: &str, lang: &str, out: &mut String) {
        push_block(out, &fence_code(code, lang));
    }
}

/// Separate blocks with exactly one blank line and skip empty ones.
fn push_block(out: &mut String, block: &str) {
    let block = block.trim();
    if block.is_empty() {
        return;
    }
    if !out.is_empty() {
        while out.ends_with('\n') {
            out.pop();
        }
        out.push_str("\n\n");
    }
    out.push_str(block);
    out.push_str("\n\n");
}

/// Final normalization: never more than two consecutive newlines (one blank
/// line), no leading/trailing whitespace. Interior hard-break spaces are
/// deliberately preserved.
fn postprocess(text: String) -> String {
    let mut out = String::with_capacity(text.len());
    let mut newline_run = 0usize;
    for c in text.chars() {
        if c == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push('\n');
            }
        } else {
            newline_run = 0;
            out.push(c);
        }
    }
    out.trim().to_string()
}

// ===========================================================================
// 5. Inline rules
// ===========================================================================

impl<'a> Converter<'a> {
    fn walk_inline(&self, node: &Rc<Node>, depth: usize, in_li: bool, buf: &mut InlineBuf) {
        if depth > MAX_DEPTH {
            self.deep_inline(node, buf);
            return;
        }
        match &node.data {
            NodeData::Text { contents } => buf.push_text(&contents.borrow()),
            NodeData::Element { .. } => {
                let name = element_name(node).unwrap_or_default();
                self.walk_inline_element(&name, node, depth, in_li, buf);
            }
            // Comments, doctypes, processing instructions.
            _ => {}
        }
    }

    fn walk_inline_element(
        &self,
        name: &str,
        node: &Rc<Node>,
        depth: usize,
        in_li: bool,
        buf: &mut InlineBuf,
    ) {
        match name {
            n if is_dropped_tag(n) => {}
            "strong" | "b" => self.wrap_inline(node, depth, in_li, buf, BOLD),
            "em" | "i" => self.wrap_inline(node, depth, in_li, buf, ITALIC),
            "s" | "strike" | "del" => self.wrap_inline(node, depth, in_li, buf, STRIKE),
            "mark" => self.wrap_inline(node, depth, in_li, buf, HIGHLIGHT),
            "span" => self.span_inline(node, depth, in_li, buf),
            "code" => {
                let code = collapse_ws(&raw_tree_text(node, 0));
                if code.is_empty() {
                    return;
                }
                buf.push_raw(&inline_code_delimited(&code));
            }
            "a" => self.link_inline(node, depth, in_li, buf),
            "img" => self.image_inline(node, buf),
            "input" => {
                if attr(node, "type").as_deref() == Some("checkbox") {
                    let checked = attr(node, "checked").is_some();
                    let marker = if checked { "[x] " } else { "[ ] " };
                    buf.push_raw(marker);
                }
            }
            "en-todo" => {
                let checked = attr(node, "checked")
                    .map(|v| v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false);
                let box_marker = if checked { "[x] " } else { "[ ] " };
                if in_li {
                    // The list supplies the bullet.
                    buf.push_raw(box_marker);
                } else {
                    buf.push_raw(&format!("- {box_marker}"));
                }
                // Label text written inside the element.
                for child in children_of(node) {
                    self.walk_inline(&child, depth + 1, in_li, buf);
                }
            }
            "en-media" => buf.push_raw(&self.render_en_media(node)),
            "br" => buf.push_hard_break(),
            // Transparent inline containers.
            "u" | "ins" | "sub" | "sup" | "q" | "cite" | "small" | "big" | "abbr" | "time"
            | "var" | "samp" | "kbd" | "wbr" | "bdi" | "bdo" | "data" | "font" | "label"
            | "button" | "textarea" | "select" | "option" | "picture" | "source" => {
                for child in children_of(node) {
                    self.walk_inline(&child, depth + 1, in_li, buf);
                }
            }
            _ => {
                // A block reached from inline context (inside a link, a
                // heading or emphasis) keeps its inline content, set apart
                // from what surrounds it. Unknown tags are transparent.
                let own_line = breaks_line(name);
                if own_line {
                    buf.block_boundary();
                }
                for child in children_of(node) {
                    self.walk_inline(&child, depth + 1, in_li, buf);
                }
                if own_line {
                    buf.block_boundary();
                }
            }
        }
    }

    /// Wrap children in an emphasis-style marker pair. Children render into
    /// their own buffer and whitespace at its edges moves outside the
    /// markers (`a<em> b</em>` → `a _b_`), exactly like the reference's
    /// flanking-whitespace pass.
    fn wrap_inline(
        &self,
        node: &Rc<Node>,
        depth: usize,
        in_li: bool,
        buf: &mut InlineBuf,
        style: u8,
    ) {
        if depth > MAX_DEPTH {
            self.deep_inline(node, buf);
            return;
        }
        let style = style & !buf.active;
        if style == 0 {
            for child in children_of(node) {
                self.walk_inline(&child, depth + 1, in_li, buf);
            }
            return;
        }
        let mut sub = buf.nested();
        sub.active |= style;
        for child in children_of(node) {
            self.walk_inline(&child, depth + 1, in_li, &mut sub);
        }
        let mut run = sub.into_run();
        let (open, close) = emphasis_markers(style);
        if run.text.contains("\n\n") {
            // Markers do not reach across a blank line: one pair per
            // paragraph.
            run.text = run
                .text
                .split("\n\n")
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| format!("{open}{part}{close}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            buf.push_run("", &run, "");
        } else if run.text.is_empty() {
            buf.push_run("", &run, "");
        } else {
            buf.push_run(open, &run, close);
        }
    }

    /// Evernote's span rule: style-driven bold/italic/highlight, otherwise
    /// transparent.
    fn span_inline(&self, node: &Rc<Node>, depth: usize, in_li: bool, buf: &mut InlineBuf) {
        self.wrap_inline(node, depth, in_li, buf, span_emphasis(node));
    }

    fn link_inline(&self, node: &Rc<Node>, depth: usize, in_li: bool, buf: &mut InlineBuf) {
        let href = attr(node, "href").unwrap_or_default();
        if !has_link_target(&href) {
            for child in children_of(node) {
                self.walk_inline(&child, depth + 1, in_li, buf);
            }
            return;
        }
        let mut sub = buf.nested();
        sub.one_line = true;
        for child in children_of(node) {
            self.walk_inline(&child, depth + 1, in_li, &mut sub);
        }
        let mut run = sub.into_run();
        if run.text.contains('\n') {
            // A blank line ends the link, and importers that repair targets
            // read one line at a time.
            let lines = run.text.split('\n').map(str::trim);
            run.text = lines
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
        }
        let href = self.rewrite_url(&href);
        // Bare links whose text is the URL collapse to an autolink — but
        // only for scheme'd URIs, since `<embeds.html>` is not an autolink
        // and would render as literal brackets.
        if run.text == href && has_uri_scheme(&href) {
            let run = InlineRun {
                text: escape_link_destination(&href),
                ..run
            };
            buf.push_run("<", &run, ">");
            return;
        }
        let mut close = format!("]({}", escape_link_destination(&href));
        let title = clean_attr(node, "title");
        if !title.is_empty() {
            close.push_str(&format!(" \"{}\"", title.replace('"', "\\\"")));
        }
        close.push(')');
        buf.push_run("[", &run, &close);
    }

    fn image_inline(&self, node: &Rc<Node>, buf: &mut InlineBuf) {
        let src = attr(node, "src").unwrap_or_default();
        if src.is_empty() {
            return;
        }
        let src = self.rewrite_url(&src);
        let alt = escape_markdown_text(&clean_attr(node, "alt"));
        let mut out = format!("![{alt}]({}", escape_link_destination(&src));
        let title = clean_attr(node, "title");
        if !title.is_empty() {
            out.push_str(&format!(" \"{}\"", title.replace('"', "\\\"")));
        }
        out.push(')');
        buf.push_raw(&out);
    }
}

// Emphasis kinds, as bits of `InlineBuf::active`.
const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const STRIKE: u8 = 4;
const HIGHLIGHT: u8 = 8;

fn emphasis_markers(style: u8) -> (&'static str, &'static str) {
    const BOLD_ITALIC: u8 = BOLD | ITALIC;
    match style {
        BOLD => ("**", "**"),
        ITALIC => ("_", "_"),
        BOLD_ITALIC => ("_**", "**_"),
        STRIKE => ("~~", "~~"),
        HIGHLIGHT => ("==", "=="),
        _ => ("", ""),
    }
}

/// The emphasis an Evernote-style `<span style>` stands for (0: none).
fn span_emphasis(node: &Node) -> u8 {
    let style = attr(node, "style").unwrap_or_default();
    match (style.contains("bold"), style.contains("italic")) {
        (true, true) => BOLD | ITALIC,
        (true, false) => BOLD,
        (false, true) => ITALIC,
        (false, false)
            if style.contains("-evernote-highlight:true;") || style.contains("--en-highlight") =>
        {
            HIGHLIGHT
        }
        (false, false) => 0,
    }
}

/// Whether an `<a href>` becomes a link. Evernote-internal schemes must
/// not: the evernote importer re-links those notes itself.
fn has_link_target(href: &str) -> bool {
    !href.is_empty() && !href.starts_with("evernote:") && !href.starts_with("-evernote-webclip:")
}

/// Whether a URL carries a scheme (`https:`, `mailto:`, …). Scheme-less
/// paths (`embeds.html`, `//host/x`) never qualify.
fn has_uri_scheme(url: &str) -> bool {
    match url.as_bytes().first() {
        Some(&b) if b.is_ascii_alphabetic() => {
            let scheme_len = url
                .bytes()
                .take_while(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
                .count();
            scheme_len > 1 && url.as_bytes().get(scheme_len) == Some(&b':')
        }
        _ => false,
    }
}

/// Turndown's escapeLinkDestination: `<>()` are backslash-escaped, and
/// destinations with spaces are wrapped in `<>`.
fn escape_link_destination(destination: &str) -> String {
    let escaped: String = destination
        .chars()
        .flat_map(|c| match c {
            '<' | '>' | '(' | ')' => vec!['\\', c],
            _ => vec![c],
        })
        .collect();
    if escaped.contains(' ') {
        format!("<{escaped}>")
    } else {
        escaped
    }
}

/// Turndown's escapeMarkdown applied to plain attribute text (image alt).
fn escape_markdown_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '*' => out.push_str("\\*"),
            '`' => out.push_str("\\`"),
            '_' => out.push_str("\\_"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            _ => out.push(c),
        }
    }
    out
}

/// Turndown's inline-code rule: newlines collapse to spaces, the delimiter
/// grows past any backtick run in the content, and space padding appears
/// when the content itself starts/ends with a backtick or is space-padded.
fn inline_code_delimited(content: &str) -> String {
    let content = content.replace('\n', " ");
    // Longest backtick run in the content decides the delimiter length.
    let mut longest_run = 0usize;
    let mut current_run = 0usize;
    for c in content.chars() {
        if c == '`' {
            current_run += 1;
            longest_run = longest_run.max(current_run);
        } else {
            current_run = 0;
        }
    }
    // Built in one allocation: re-counting the delimiter per push was
    // quadratic in the longest backtick run.
    let delimiter = "`".repeat(longest_run + 1);
    let starts_backtick = content.starts_with('`');
    let ends_backtick = content.ends_with('`');
    let space_padded = content.len() > 1 && content.starts_with(' ') && content.ends_with(' ');
    let pad = if starts_backtick || ends_backtick || space_padded {
        " "
    } else {
        ""
    };
    format!("{delimiter}{pad}{content}{pad}{delimiter}")
}

// ===========================================================================
// 6. Lists and task items
// ===========================================================================

impl<'a> Converter<'a> {
    /// Render a `ul`/`ol`. Each nesting level is indented by the width of
    /// its parent item's marker, two columns under `- `, three under `1. `;
    /// with less, CommonMark ends the item.
    fn render_list(&self, list: &Rc<Node>, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return self.deep_text(list);
        }
        let name = element_name(list).unwrap_or_default();
        let ordered = name == "ol";
        let start = attr(list, "start")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(1);
        let mut lines: Vec<String> = Vec::new();
        let mut loose = InlineBuf::new();
        let mut counter = start;
        // Marker width of the item `lines` ends with.
        let mut last_item_width = None;
        for child in children_of(list) {
            match element_name(&child).as_deref() {
                Some("li") => {
                    // Loose text sitting between items becomes its own line.
                    if !loose.is_empty() {
                        let text = std::mem::take(&mut loose).finish();
                        let text = text.trim();
                        if !text.is_empty() {
                            lines.push(text.to_string());
                        }
                    }
                    let number = if ordered {
                        let n = counter;
                        // `start` is attacker-controlled; u64::MAX + 1 would
                        // panic in debug builds.
                        counter = counter.saturating_add(1);
                        Some(n)
                    } else {
                        None
                    };
                    lines.push(self.render_list_item(&child, number, depth + 1));
                    last_item_width = Some(list_marker(number).len());
                }
                Some("ul" | "ol") => {
                    // Malformed markup: a sibling list directly under a list.
                    // Nest it under the previous item like the reference's
                    // sublist fixup.
                    let rendered = self.render_list(&child, depth + 1);
                    match lines.last_mut().zip(last_item_width) {
                        Some((last, width)) => {
                            let nested_indent = " ".repeat(width);
                            for line in rendered.split('\n') {
                                last.push('\n');
                                if !line.is_empty() {
                                    last.push_str(&nested_indent);
                                    last.push_str(line);
                                }
                            }
                        }
                        None => lines.push(rendered),
                    }
                }
                _ => self.walk_inline(&child, depth + 1, false, &mut loose),
            }
        }
        let text = loose.finish();
        let text = text.trim();
        if !text.is_empty() {
            lines.push(text.to_string());
        }
        lines.join("\n")
    }

    /// One `li`. The checkbox may come from the item's own `--en-checked`
    /// style (Evernote v10 tasks) or from a leading `en-todo`/checkbox input
    /// rendered inline. Paragraphs inside the item join with a blank line +
    /// continuation indent; a trailing nested list joins tightly (single
    /// newline), matching the reference's list rule.
    fn render_list_item(&self, li: &Rc<Node>, number: Option<u64>, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return self.deep_text(li);
        }
        let style = attr(li, "style").unwrap_or_default();
        let checkbox = if style.contains("--en-checked:true") {
            "[x] "
        } else if style.contains("--en-checked:false") {
            "[ ] "
        } else {
            ""
        };
        let bullet = list_marker(number);
        // Nesting accumulates through the parent items' own passes. The
        // checkbox is part of the item's text, not of its marker.
        let indent = " ".repeat(bullet.len());
        let marker = format!("{bullet}{checkbox}");

        let mut content = String::new();
        let mut para = InlineBuf::new();
        let all_children = children_of(li);
        let last_element_index = all_children
            .iter()
            .rposition(|c| matches!(c.data, NodeData::Element { .. }));
        for (i, child) in all_children.iter().enumerate() {
            let is_last_element = last_element_index == Some(i);
            match element_name(child).as_deref() {
                Some("ul" | "ol") => {
                    self.flush_paragraph(&mut para, &mut content);
                    let rendered = self.render_list(child, depth + 1);
                    // Tight join only when the list is the item's last child;
                    // otherwise keep the blank-line block separation.
                    while content.ends_with('\n') {
                        content.pop();
                    }
                    if !content.is_empty() {
                        content.push_str(if is_last_element { "\n" } else { "\n\n" });
                    }
                    content.push_str(&rendered);
                }
                _ => self.walk_flow(child, depth + 1, true, &mut para, &mut content),
            }
        }
        self.flush_paragraph(&mut para, &mut content);

        let content = content.trim_matches('\n');
        if content.is_empty() {
            return marker.trim_end().to_string();
        }
        let mut item = String::new();
        for (i, line) in content.split('\n').enumerate() {
            if i == 0 {
                item.push_str(&marker);
                item.push_str(line);
            } else {
                item.push('\n');
                if !line.is_empty() {
                    item.push_str(&indent);
                    item.push_str(line);
                }
            }
        }
        item
    }
}

fn list_marker(number: Option<u64>) -> String {
    match number {
        Some(n) => format!("{n}. "),
        None => "- ".to_string(),
    }
}

// ===========================================================================
// 7. Tables (GFM pipe tables)
// ===========================================================================

impl<'a> Converter<'a> {
    fn render_table(&self, table: &Rc<Node>, depth: usize) -> String {
        if depth > MAX_DEPTH {
            return self.deep_text(table);
        }
        let mut rows: Vec<(Vec<String>, bool)> = Vec::new();
        let mut seen_tbody = false;
        for child in element_children_of(table) {
            match element_name(&child).as_deref() {
                // The caption goes above the table (see `walk_block`).
                Some("colgroup") | Some("caption") => {}
                Some("thead") => {
                    for tr in element_children_of(&child) {
                        if element_name(&tr).as_deref() == Some("tr") {
                            let cells = self.render_table_row(&tr, depth);
                            rows.push((cells, true));
                        }
                    }
                }
                Some("tbody") | Some("tfoot") => {
                    let is_first_tbody = !seen_tbody;
                    seen_tbody = true;
                    let mut first = true;
                    for tr in element_children_of(&child) {
                        if element_name(&tr).as_deref() != Some("tr") {
                            continue;
                        }
                        let cells = self.render_table_row(&tr, depth);
                        // GFM heading-row rule: the first row of the first
                        // tbody is a header when every cell is a `th`.
                        let all_th = element_children_of(&tr)
                            .iter()
                            .all(|c| matches!(element_name(c).as_deref(), Some("th")));
                        let header = first && is_first_tbody && all_th;
                        rows.push((cells, header));
                        first = false;
                    }
                }
                Some("tr") => {
                    let cells = self.render_table_row(&child, depth);
                    // Direct table child: header when it is the first row
                    // and every cell is a `th`.
                    let all_th = element_children_of(&child)
                        .iter()
                        .all(|c| matches!(element_name(c).as_deref(), Some("th")));
                    rows.push((cells, rows.is_empty() && all_th));
                }
                _ => {}
            }
        }
        if rows.is_empty() {
            return String::new();
        }
        let mut header: Option<Vec<String>> = None;
        let mut body: Vec<Vec<String>> = Vec::new();
        for (cells, is_header) in rows {
            if is_header && header.is_none() {
                header = Some(cells);
            } else {
                body.push(cells);
            }
        }
        let width = header
            .as_ref()
            .map(|h| h.len())
            .unwrap_or(0)
            .max(body.iter().map(|r| r.len()).max().unwrap_or(0));
        if width == 0 {
            return String::new();
        }
        let header = header.unwrap_or_else(|| vec![String::new(); width]);
        // Padding every body row to the widest row turns one wide row plus
        // many short ones into rows*width cells of output (quadratic in the
        // input). GFM fills missing cells itself, so past a budget relative
        // to the real cell count the short rows are left unpadded.
        let real_cells: usize = body.iter().map(Vec::len).sum();
        let missing_cells: usize = body.iter().map(|r| width - r.len()).sum();
        let pad_rows = missing_cells <= real_cells.saturating_mul(8) + 4_096;
        let mut lines = Vec::with_capacity(body.len() + 2);
        lines.push(render_table_row_line(&header, width));
        lines.push(render_table_row_line(
            &vec!["---".to_string(); width],
            width,
        ));
        for row in body {
            let row_width = if pad_rows { width } else { row.len().max(1) };
            lines.push(render_table_row_line(&row, row_width));
        }
        lines.join("\n")
    }

    fn render_table_row(&self, tr: &Rc<Node>, depth: usize) -> Vec<String> {
        element_children_of(tr)
            .iter()
            .filter(|c| matches!(element_name(c).as_deref(), Some("td") | Some("th")))
            .map(|c| self.render_table_cell(c, depth))
            .collect()
    }

    /// Cell content: block mode (so paragraphs and lists convert), then all
    /// line breaks become `<br>` because a pipe-table cell is one line.
    fn render_table_cell(&self, cell: &Rc<Node>, depth: usize) -> String {
        let content = self.render_blocks(cell, depth + 1);
        let content = content.trim();
        if content.is_empty() {
            return String::new();
        }
        let single_line = content
            .split('\n')
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("<br>");
        single_line.replace('|', "\\|")
    }
}

fn render_table_row_line(cells: &[String], width: usize) -> String {
    let mut line = String::from("| ");
    for i in 0..width {
        if let Some(cell) = cells.get(i) {
            line.push_str(cell);
        }
        line.push_str(" | ");
    }
    line.pop(); // trailing space
    line
}

// ===========================================================================
// 8. Evernote rules
// ===========================================================================

impl<'a> Converter<'a> {
    /// `en-media`: the hash + type attrs become a vault embed
    /// (`![](name)`) for every attachment type. A media mapper
    /// wins when installed; otherwise the default `hash.<ext>` name flows
    /// through the URL rewriter.
    fn render_en_media(&self, node: &Rc<Node>) -> String {
        let hash = attr(node, "hash").unwrap_or_default();
        if hash.is_empty() {
            return String::new();
        }
        let mime = attr(node, "type").unwrap_or_default();
        let name = match &self.opts.media_mapper {
            Some(mapper) => match mapper(&hash, &mime) {
                Some(name) => name,
                None => default_media_name(&hash, &mime, self),
            },
            None => default_media_name(&hash, &mime, self),
        };
        // Same escaping as <a>/<img>: a mapped name like `my photo (1).png`
        // otherwise ends the destination early and the link never renders.
        let name = escape_link_destination(&name);
        // Every attachment embeds, not just images: the reference writes
        // `![[attachments/sample.pdf]]` for a PDF, and an empty `[](...)`
        // link has no text to click.
        format!("![]({name})")
    }

    /// `en-crypt`: the ciphertext is the note's only copy, so it is kept as
    /// a code block labeled with Evernote's own hint.
    fn render_en_crypt(&self, node: &Rc<Node>) -> String {
        let hint = attr(node, "hint").unwrap_or_default();
        let cipher = raw_tree_text(node, 0).trim().to_string();
        let header = if hint.is_empty() {
            "Encrypted content:".to_string()
        } else {
            format!("Encrypted content (hint: {hint}):")
        };
        format!("{header}\n\n```\n{cipher}\n```")
    }
}

fn default_media_name(hash: &str, mime: &str, converter: &Converter) -> String {
    let ext = extension_for_mime(mime);
    let rewritten = converter.rewrite_url(hash);
    if ext.is_empty() {
        rewritten
    } else {
        format!("{rewritten}.{ext}")
    }
}

// ===========================================================================
// 9. Raw-text helpers + style sniffing
// ===========================================================================

impl<'a> Converter<'a> {
    /// The past-`MAX_DEPTH` fallback as a string (see `deep_inline`).
    fn deep_text(&self, node: &Rc<Node>) -> String {
        let mut buf = InlineBuf::new();
        self.deep_inline(node, &mut buf);
        buf.finish()
    }

    /// Flatten an over-deep subtree into inline content without
    /// recursion. Structure (lists, tables, emphasis) is lost, but images,
    /// Evernote media, and link targets are kept: the old text-only
    /// fallback silently dropped every embed and href below the cutoff.
    fn deep_inline(&self, node: &Rc<Node>, buf: &mut InlineBuf) {
        enum Step {
            Visit(Rc<Node>),
            /// Close a link opened with `[`; holds the escaped destination.
            CloseLink(String),
            /// The end of a block element: keep its words apart from the next.
            EndBlock,
        }
        let mut stack = vec![Step::Visit(node.clone())];
        while let Some(step) = stack.pop() {
            let current = match step {
                Step::Visit(current) => current,
                Step::CloseLink(destination) => {
                    buf.push_raw(&format!("]({destination})"));
                    continue;
                }
                Step::EndBlock => {
                    buf.pending_space = true;
                    continue;
                }
            };
            match &current.data {
                NodeData::Text { contents } => buf.push_text(&contents.borrow()),
                NodeData::Element { .. } => {
                    match element_name(&current).unwrap_or_default().as_str() {
                        "br" => {
                            buf.push_hard_break();
                            continue;
                        }
                        "img" => {
                            self.image_inline(&current, buf);
                            continue;
                        }
                        "en-media" => {
                            buf.push_raw(&self.render_en_media(&current));
                            continue;
                        }
                        "a" => {
                            let href = attr(&current, "href").unwrap_or_default();
                            if has_link_target(&href) {
                                buf.push_raw("[");
                                let destination = escape_link_destination(&self.rewrite_url(&href));
                                stack.push(Step::CloseLink(destination));
                            }
                        }
                        n if is_dropped_tag(n) => continue,
                        n if breaks_line(n) => {
                            buf.pending_space = true;
                            stack.push(Step::EndBlock);
                        }
                        _ => {}
                    }
                    // Reverse so the first child is visited first.
                    stack.extend(children_of(&current).into_iter().rev().map(Step::Visit));
                }
                _ => {}
            }
        }
    }
}

/// Verbatim text under a node: text nodes as-is, `<br>` as newline,
/// everything else transparent. Used for code blocks and ciphertext, where
/// whitespace must not be collapsed. Iterative (explicit stack): code and
/// ciphertext can sit under arbitrarily deep markup.
fn raw_tree_text(node: &Rc<Node>, _depth: usize) -> String {
    let mut out = String::new();
    let mut stack: Vec<Rc<Node>> = vec![node.clone()];
    while let Some(current) = stack.pop() {
        match &current.data {
            NodeData::Text { contents } => out.push_str(&contents.borrow()),
            NodeData::Element { name, .. } => {
                if name.local.to_string().eq_ignore_ascii_case("br") {
                    out.push('\n');
                    continue;
                }
                // Reverse so the first child is popped first.
                stack.extend(children_of(&current).into_iter().rev());
            }
            _ => {}
        }
    }
    out
}

/// The reference's `readCode` for style-driven div code blocks: block
/// elements (DIV/P/LI/TR) force line breaks around their content in the
/// parent's buffer, so Evernote's one-div-per-line code reconstructs
/// exactly.
fn raw_code_text(node: &Rc<Node>, depth: usize) -> String {
    let mut code = String::new();
    raw_code_text_into(node, depth, &mut code);
    code.replace('\u{a0}', " ")
}

fn raw_code_text_into(node: &Rc<Node>, depth: usize, code: &mut String) {
    if depth > MAX_DEPTH * 2 {
        return;
    }
    let break_before = |code: &mut String| {
        if !code.is_empty() && !code.ends_with('\n') {
            code.push('\n');
        }
    };
    match &node.data {
        NodeData::Text { contents } => code.push_str(&contents.borrow()),
        NodeData::Element { name, .. } => {
            let tag = name.local.to_string();
            if tag.eq_ignore_ascii_case("br") {
                code.push('\n');
                return;
            }
            let own_line = matches!(tag.to_uppercase().as_str(), "DIV" | "P" | "LI" | "TR");
            if own_line {
                break_before(code);
            }
            for child in children_of(node) {
                raw_code_text_into(&child, depth + 1, code);
            }
            if own_line {
                break_before(code);
            }
        }
        _ => {}
    }
}

/// Collapse whitespace runs (including non-breaking spaces) to single spaces,
/// trimming the edges — the inline-run whitespace model as a plain function,
/// used for inline code content.
fn collapse_ws(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending = false;
    for c in raw.chars() {
        if c.is_whitespace() || c == '\u{a0}' {
            if !out.is_empty() {
                pending = true;
            }
        } else {
            if pending {
                out.push(' ');
                pending = false;
            }
            out.push(c);
        }
    }
    out
}

/// Pull `flag:value` out of an Evernote style attribute value.
fn style_flag_value(style: &str, flag: &str) -> String {
    style
        .split(flag)
        .nth(1)
        .map(|rest| rest.split(';').next().unwrap_or("").trim().to_string())
        .unwrap_or_default()
}

/// Code-block language from an Evernote style attribute (`-en-syntaxLanguage:`
/// / `-en-codeblockLanguage:`), validated and with non-highlighting names
/// dropped, exactly like the reference.
fn code_language_from_style(style: &str) -> String {
    for flag in ["-en-syntaxLanguage:", "-en-codeblockLanguage:"] {
        let lang = style_flag_value(style, flag).to_lowercase();
        if lang.is_empty() {
            continue;
        }
        let valid = !lang.is_empty()
            && lang.chars().all(|c| {
                c.is_ascii_lowercase() || matches!(c, '0'..='9' | '+' | '#' | '.' | '_' | '-')
            });
        if valid && !matches!(lang.as_str(), "plaintext" | "text" | "none") {
            return lang;
        }
    }
    String::new()
}

/// Fenced code with fence-length growth: code that itself contains ``` gets
/// a longer fence so the block survives round-trips.
fn fence_code(code: &str, lang: &str) -> String {
    let code = code.trim_matches('\n');
    let mut fence_size = 3usize;
    let bytes = code.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let start = i;
            while i < bytes.len() && bytes[i] == b'`' {
                i += 1;
            }
            if i - start >= fence_size {
                fence_size = i - start + 1;
            }
        } else {
            i += 1;
        }
    }
    let fence = "`".repeat(fence_size);
    format!("{fence}{lang}\n{code}\n{fence}")
}

/// Language hint from `class="language-x"` / `class="lang-x"` on the code
/// (or pre) element.
fn language_from_class(node: &Rc<Node>) -> String {
    attr(node, "class")
        .unwrap_or_default()
        .split_whitespace()
        .find_map(|token| {
            let rest = token
                .strip_prefix("language-")
                .or_else(|| token.strip_prefix("lang-"))?;
            let rest = rest.trim();
            if rest.is_empty() {
                None
            } else {
                Some(rest.to_string())
            }
        })
        .unwrap_or_default()
}

// ===========================================================================
// 10. `pre` rendering (block rule that needs the raw-text helpers above)
// ===========================================================================

impl<'a> Converter<'a> {
    fn render_pre(&self, node: &Rc<Node>, out: &mut String) {
        let children = element_children_of(node);
        let first = children.first();
        let (code, lang_node) = match first {
            Some(child) if element_name(child).as_deref() == Some("code") => {
                (raw_tree_text(child, 0), Some(child.clone()))
            }
            _ => (raw_tree_text(node, 0), None),
        };
        // Language hint may sit on the inner <code> or on the <pre> itself.
        let lang = lang_node
            .as_ref()
            .and_then(|c| {
                let l = language_from_class(c);
                if l.is_empty() {
                    None
                } else {
                    Some(l)
                }
            })
            .unwrap_or_else(|| language_from_class(node));
        self.fenced_code_block(&code, &lang, out);
    }
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // ---- previously existing test names ---------------------------------

    #[test]
    fn headings_and_paragraphs() {
        let md = html_to_markdown("<h1>Title</h1><p>Hello <em>world</em>.</p>");
        assert!(md.contains("# Title"));
        assert!(md.contains("Hello _world_."));
    }

    #[test]
    fn links_and_images() {
        let md = html_to_markdown(
            "<p><a href=\"https://example.test\">site</a> <img src=\"a.png\" alt=\"pic\"></p>",
        );
        assert!(md.contains("[site](https://example.test)"));
        assert!(md.contains("![pic](a.png)"));
    }

    #[test]
    fn lists_and_tasks() {
        let md = html_to_markdown("<ul><li>one</li><li>two<ul><li>nested</li></ul></li></ul>");
        assert_eq!(md, "- one\n- two\n  - nested");

        let md = html_to_markdown("<ol><li>first</li><li>second</li></ol>");
        assert!(md.contains("1. first"));
        assert!(md.contains("2. second"));
    }

    #[test]
    fn code_blocks() {
        let md = html_to_markdown("<pre><code class=\"language-rust\">fn main() {}</code></pre>");
        assert!(md.contains("```rust"));
        assert!(md.contains("fn main() {}"));
    }

    #[test]
    fn inline_code_escapes_backticks() {
        let md = html_to_markdown("<p><code>a ` b</code> and <code>x</code></p>");
        assert!(md.contains("``a ` b``"));
        assert!(md.contains("`x`"));
    }

    #[test]
    fn blockquote_and_hr() {
        let md = html_to_markdown("<blockquote><p>quoted</p></blockquote><hr>");
        assert!(md.contains("> quoted"));
        assert!(md.contains("---"));
    }

    #[test]
    fn tables() {
        let md = html_to_markdown(
            "<table><thead><tr><th>A</th><th>B</th></tr></thead><tbody><tr><td>1</td><td>2</td></tr></tbody></table>",
        );
        assert!(md.contains("| A | B |"));
        assert!(md.contains("| --- | --- |"));
        assert!(md.contains("| 1 | 2 |"));
    }

    #[test]
    fn script_and_style_stripped() {
        let md = html_to_markdown("<style>p{}</style><script>x()</script><p>kept</p>");
        assert!(!md.contains("script"));
        assert!(md.contains("kept"));

        // In the body they are met as inline content.
        let md = html_to_markdown(
            "<p>Hi</p><style>p{color:red}</style><script>var a=1;</script>\
             <noscript><img src=x.png></noscript>\
             <p>a <span><script>b()</script></span>c</p>",
        );
        assert_eq!(md, "Hi\n\na c");
    }

    #[test]
    fn url_rewriter_applies() {
        let opts = HtmlToMarkdownOptions::default().with_rewriter(|u: &str| format!("![[{u}]]"));
        let md = html_to_markdown_with_options("<img src=\"pic.png\">", &opts);
        assert!(md.contains("![[pic.png]]"));
    }

    // ---- fixture-derived: tests/html/links.html --------------------------

    #[test]
    fn links_fixture_renders_markdown_links() {
        let md = html_to_markdown(
            "<ul>\
             <li><a href=\"embeds.html\">embeds.html</a></li>\
             <li><a href=\"../html/embeds.html#\">../html/embeds.html#</a></li>\
             <li><a href=\"special%20filename%23.html\">special%20filename%23.html</a></li>\
             <li><a href=\"404.html\">404.html</a></li>\
             </ul>",
        );
        assert!(md.contains("- [embeds.html](embeds.html)"));
        assert!(md.contains("- [../html/embeds.html#](../html/embeds.html#)"));
        assert!(md.contains("- [special%20filename%23.html](special%20filename%23.html)"));
        assert!(md.contains("- [404.html](404.html)"));
    }

    #[test]
    fn links_fixture_autolinks_bare_urls() {
        let md = html_to_markdown(
            "<ul>\
             <li><a href=\"https://example.com\">https://example.com</a></li>\
             <li><a href=\"https://example.com?example\">https://example.com?example</a></li>\
             </ul>",
        );
        assert!(md.contains("- <https://example.com>"));
        assert!(md.contains("- <https://example.com?example>"));
    }

    #[test]
    fn links_fixture_angle_wraps_destinations_with_spaces() {
        let md = html_to_markdown("<p><a href=\"attachments/my file.png\">pic</a></p>");
        assert!(md.contains("[pic](<attachments/my file.png>)"));
    }

    #[test]
    fn link_title_attribute_is_preserved() {
        let md = html_to_markdown("<p><a href=\"https://x.test\" title=\"The X\">x</a></p>");
        assert_eq!(md, "[x](https://x.test \"The X\")");
    }

    #[test]
    fn evernote_scheme_hrefs_keep_text_only() {
        let md = html_to_markdown("<p><a href=\"evernote:///view/abc\">my note</a></p>");
        assert_eq!(md, "my note");
    }

    // ---- fixture-derived: tests/html/tables.html --------------------------

    #[test]
    fn tables_fixture_renders_gfm_tables() {
        let md = html_to_markdown(
            "<h2>Reading list</h2>\
             <table>\
             <thead><tr><th>Title</th><th>Author</th><th>Year</th></tr></thead>\
             <tbody>\
             <tr><td>The Dispossessed</td><td>Le Guin</td><td>1974</td></tr>\
             <tr><td><em>Piranesi</em></td><td>Clarke</td><td>2020</td></tr>\
             <tr><td>A | in a title</td><td>Someone</td><td></td></tr>\
             </tbody></table>",
        );
        assert!(md.contains("## Reading list"));
        assert!(md.contains("| Title | Author | Year |"));
        assert!(md.contains("| --- | --- | --- |"));
        assert!(md.contains("| The Dispossessed | Le Guin | 1974 |"));
        assert!(md.contains("| _Piranesi_ | Clarke | 2020 |"));
        assert!(md.contains("| A \\| in a title | Someone |  |"));
    }

    #[test]
    fn tables_fixture_without_header_row() {
        let md = html_to_markdown(
            "<table>\
             <tr><td>Kyoto</td><td>3 nights</td></tr>\
             <tr><td>Osaka</td><td>2 nights</td></tr>\
             </table>",
        );
        assert_eq!(
            md,
            "|  |  |\n| --- | --- |\n| Kyoto | 3 nights |\n| Osaka | 2 nights |"
        );
    }

    #[test]
    fn tables_fixture_cells_hold_multiple_blocks() {
        let md = html_to_markdown(
            "<table>\
             <tr><th>Stop</th><th>Notes</th></tr>\
             <tr><td>Nara</td><td><p>Deer park.</p><p>Go early.</p></td></tr>\
             <tr><td>Kobe</td><td><ul><li>Harbour</li><li>Beef</li></ul></td></tr>\
             </table>",
        );
        assert!(md.contains("| Nara | Deer park.<br><br>Go early. |"));
        assert!(md.contains("| Kobe | - Harbour<br>- Beef |"));
    }

    // ---- fixture-derived: tests/html/embeds.html ---------------------------

    #[test]
    fn embeds_fixture_renders_images() {
        let md = html_to_markdown(
            "<h2>image</h2>\
             <figure><figcaption>image.png</figcaption>\
             <img src=\"attachments/image.png\" /></figure>\
             <figure><figcaption>icon.png</figcaption>\
             <img src=\"attachments/icon.png\" /></figure>",
        );
        assert!(md.contains("## image"));
        assert!(md.contains("image.png\n\n![](attachments/image.png)"));
        assert!(md.contains("icon.png\n\n![](attachments/icon.png)"));
    }

    // ---- inline behavior ---------------------------------------------------

    #[test]
    fn whitespace_collapses_and_emphasis_stays_glued() {
        // Mirror of the reference converter's own recorded behaviors.
        let md = html_to_markdown("<p>\n  hello\n\tworld   again\n</p>");
        assert_eq!(md, "hello world again");

        let md = html_to_markdown("<p>a <em> b</em> c</p>");
        assert_eq!(md, "a _b_ c");

        let md = html_to_markdown("<p>pre<strong>mid</strong>post</p>");
        assert_eq!(md, "pre**mid**post");

        let md = html_to_markdown("<p>foo <b>bar</b> baz</p>");
        assert_eq!(md, "foo **bar** baz");

        // Elements that add no markup keep the spaces around them.
        for (html, expected) in [
            ("Hello <span>world</span>! ok", "Hello world! ok"),
            (
                "Call <span style=\"color:red\">Bob</span> now",
                "Call Bob now",
            ),
            ("a <span>b</span>c", "a bc"),
            ("<span>Hello </span><span>world</span>", "Hello world"),
            ("see <a href=\"evernote:///x\">Note</a> and", "see Note and"),
            ("see <a>x</a> and", "see x and"),
            ("see <a href=\"\">empty</a>", "see empty"),
        ] {
            assert_eq!(html_to_markdown(&format!("<p>{html}</p>")), expected);
        }
    }

    #[test]
    fn whitespace_at_the_edge_of_an_element_moves_outside_its_markers() {
        for (html, expected) in [
            ("<b>Name: </b>John", "**Name:** John"),
            ("John<i> x</i>", "John _x_"),
            ("x<i> b </i>y", "x _b_ y"),
            ("a<s> b </s>c", "a ~~b~~ c"),
            ("x<span style=\"font-weight:bold\"> b </span>y", "x **b** y"),
            ("<a href=\"u\">c </a>d", "[c](u) d"),
            ("a <a href=\"u\"> b </a>c", "a [b](u) c"),
            (
                "a<a href=\"https://x.test\"> https://x.test </a>c",
                "a <https://x.test> c",
            ),
            // Nested elements hand the space on.
            ("a<b><i> b </i></b>c", "a **_b_** c"),
            ("a<b> </b>b", "a b"),
            ("<b>Heading<br></b>text", "**Heading**  \ntext"),
            ("text<b><br>Heading</b>", "text  \n**Heading**"),
        ] {
            assert_eq!(html_to_markdown(&format!("<p>{html}</p>")), expected);
        }
    }

    #[test]
    fn a_task_whose_text_is_in_a_span_stays_a_task() {
        for html in [
            "<ul><li><input type=\"checkbox\"><span>milk</span></li></ul>",
            "<ul><li><input type=\"checkbox\"><span> milk</span></li></ul>",
            "<ul><li><en-todo/> <span>milk</span></li></ul>",
        ] {
            assert_eq!(html_to_markdown(html), "- [ ] milk", "{html}");
        }
    }

    #[test]
    fn a_task_whose_text_is_in_a_block_stays_a_task() {
        for (item, expected) in [
            (
                "<label><input type=\"checkbox\"><div>milk</div></label>",
                "- [ ] milk",
            ),
            (
                "<span><input type=\"checkbox\" checked> <p>milk</p></span>",
                "- [x] milk",
            ),
            (
                "<input type=\"checkbox\"><div></div><div>milk</div><div>eggs</div>",
                "- [ ] milk\n\n  eggs",
            ),
            // A list is not the text of the box.
            (
                "<input type=\"checkbox\"><div><ul><li>a</li></ul></div>",
                "- [ ]\n\n  - a",
            ),
        ] {
            let html = format!("<ul><li>{item}</li></ul>");
            assert_eq!(html_to_markdown(&html), expected, "{html}");
        }
    }

    #[test]
    fn a_link_with_line_breaks_in_it_stays_on_one_line() {
        for (html, expected) in [
            (
                "<a href=\"b.html\"><img src=\"t.png\"><br>Caption</a>",
                "[![](t.png) Caption](b.html)",
            ),
            ("<a href=\"u\">a<br><br>b</a>", "[a b](u)"),
            ("<a href=\"u\">a<br></a>b", "[a](u)  \nb"),
        ] {
            assert_eq!(html_to_markdown(html), expected, "{html}");
        }
    }

    #[test]
    fn mark_becomes_a_highlight() {
        let md = html_to_markdown("<h2><mark>A Highlighted Heading</mark></h2>");
        assert_eq!(md, "## ==A Highlighted Heading==");
        // An inner highlight must not double the markers.
        let md = html_to_markdown(
            "<p><mark>a <span style=\"--en-highlight:yellow\">b</span></mark></p>",
        );
        assert_eq!(md, "==a b==");
    }

    // ---- blocks inside inline elements ---------------------------------------

    #[test]
    fn blocks_inside_inline_elements_keep_images_links_and_breaks() {
        for (html, expected) in [
            (
                "<a href=\"http://x.com\"><div><img src=\"i.png\"></div></a>",
                "[![](i.png)](http://x.com)",
            ),
            (
                "<a href=\"u\"><h3>Title</h3><p>text <img src=\"i.png\"></p></a>",
                "[Title text ![](i.png)](u)",
            ),
            (
                "<span><div>Line1 <a href=\"u\">l</a><img src=\"i.png\"></div>\
                 <div>Line2</div></span>",
                "Line1 [l](u)![](i.png)\n\nLine2",
            ),
            ("<b><p>one</p><p>two</p></b>", "**one  \ntwo**"),
            // Emphasis cannot reach across a blank line.
            (
                "<b><div>one</div><div><br></div><div>two</div></b>",
                "**one**\n\n**two**",
            ),
            ("<b><h1>T</h1><ul><li>x</li></ul></b>", "# T\n\n- x"),
            (
                "<my-app><h1>T</h1><p>one <img src=\"i.png\"></p><ul><li>x</li></ul></my-app>",
                "# T\n\none ![](i.png)\n\n- x",
            ),
            // Text around the block joins the paragraphs next to it.
            ("a <font>b<div>c</div>d</font> e", "a b\n\nc\n\nd e"),
            (
                "<ul><li><span><div>a</div><div>b</div></span></li></ul>",
                "- a\n\n  b",
            ),
            ("<h2>a<div>b</div></h2>", "## a b"),
        ] {
            assert_eq!(html_to_markdown(html), expected, "{html}");
        }
    }

    #[test]
    fn a_table_left_inside_a_paragraph_is_still_a_table() {
        // No doctype: quirks mode keeps the table in the open `<p>`.
        let md = html_to_markdown(
            "<p>intro<table><tr><th>h</th></tr><tr><td><a href=\"u\">bee</a></td></tr></table>",
        );
        assert_eq!(md, "intro\n\n| h |\n| --- |\n| [bee](u) |");
    }

    #[test]
    fn table_captions_are_kept_above_the_table() {
        let md =
            html_to_markdown("<table><caption>Cap <b>one</b></caption><tr><th>a</th></tr></table>");
        assert_eq!(md, "Cap **one**\n\n| a |\n| --- |");
        let md = html_to_markdown("<table><caption>Only</caption></table>");
        assert_eq!(md, "Only");
        // Inside a cell everything stays on the row's line.
        let md = html_to_markdown(
            "<table><tr><th><table><caption>C</caption><tr><td>1</td></tr></table></th></tr></table>",
        );
        assert_eq!(md.lines().count(), 2, "{md}");
        assert!(md.contains("C<br>"), "{md}");
    }

    #[test]
    fn hard_break_is_two_spaces_inside_paragraph() {
        let md = html_to_markdown("<p>line1<br>line2</p><p>next</p>");
        assert_eq!(md, "line1  \nline2\n\nnext");
    }

    #[test]
    fn text_is_escaped_like_turndown() {
        let md = html_to_markdown("<p>foo_bar and 2*3 [bracketed] `tick`</p>");
        // Intra-word underscore is restored by the reference pipeline's
        // post-pass; other conflicts stay escaped.
        assert_eq!(md, "foo_bar and 2\\*3 \\[bracketed\\] \\`tick\\`");

        let md = html_to_markdown("<p>- item</p>");
        assert_eq!(md, "\\- item");

        let md = html_to_markdown("<p>1. first</p>");
        assert_eq!(md, "1\\. first");
    }

    #[test]
    fn inline_code_padding_and_growth() {
        // Content starting/ending with a backtick gets space padding.
        let md = html_to_markdown("<p><code>`x`</code></p>");
        assert_eq!(md, "`` `x` ``");

        // Delimiter grows past the content's backtick runs.
        let md = html_to_markdown("<p><code>a ``` b</code></p>");
        assert_eq!(md, "````a ``` b````");
    }

    #[test]
    fn setext_headings_option_underlines_h1_h2() {
        let opts = HtmlToMarkdownOptions {
            setext_headings: true,
            ..HtmlToMarkdownOptions::default()
        };
        let md = html_to_markdown_with_options("<h1>Title</h1><h2>Sub</h2><h3>Deep</h3>", &opts);
        assert!(md.contains("Title\n====="));
        assert!(md.contains("Sub\n---"));
        assert!(md.contains("### Deep"));
    }

    // ---- lists ---------------------------------------------------------------

    #[test]
    fn ordered_list_honors_start_attribute() {
        let md = html_to_markdown("<ol start=\"3\"><li>x</li><li>y</li></ol>");
        assert_eq!(md, "3. x\n4. y");
    }

    #[test]
    fn nested_lists_indent_two_spaces_per_level() {
        let md = html_to_markdown(
            "<ul><li>one<ul><li>deep<ul><li>deeper</li></ul></li></ul></li><li>two</li></ul>",
        );
        assert_eq!(md, "- one\n  - deep\n    - deeper\n- two");
    }

    #[test]
    fn content_of_a_numbered_item_is_indented_by_its_marker() {
        let md = html_to_markdown("<ol><li>one<ul><li>nested</li></ul></li></ol>");
        assert_eq!(md, "1. one\n   - nested");
        let md =
            html_to_markdown("<ol><li>a<ol><li>b</li></ol></li><li><p>c</p><p>d</p></li></ol>");
        assert_eq!(md, "1. a\n   1. b\n2. c\n\n   d");
        let md = html_to_markdown("<ol start=\"10\"><li>a<p>b</p><ul><li>c</li></ul></li></ol>");
        assert_eq!(md, "10. a\n\n    b\n    - c");
        // The checkbox is item text, not marker.
        let md =
            html_to_markdown("<ul><li style=\"--en-checked:true;\">a<ul><li>b</li></ul></li></ul>");
        assert_eq!(md, "- [x] a\n  - b");
    }

    #[test]
    fn a_list_directly_in_a_list_nests_under_the_previous_item() {
        // Word, Google Docs and Evernote write nested lists this way.
        let md = html_to_markdown(
            "<div><div><ul><li>a</li><ul><li>b</li><ul><li>c</li></ul></ul><li>d</li></ul></div></div>",
        );
        assert_eq!(md, "- a\n  - b\n    - c\n- d");
        let md = html_to_markdown("<ol><li>a</li><ol><li>b</li></ol></ol>");
        assert_eq!(md, "1. a\n   1. b");
    }

    #[test]
    fn list_item_paragraphs_join_with_continuation_indent() {
        let md =
            html_to_markdown("<ul><li>text<p>second para</p><ul><li>nested</li></ul></li></ul>");
        assert_eq!(md, "- text\n\n  second para\n  - nested");
    }

    #[test]
    fn evernote_renders_en_todo_tasks() {
        let md = html_to_markdown(
            "<ul>\
             <li><en-todo checked=\"true\"/>done</li>\
             <li><en-todo/>open</li>\
             </ul>",
        );
        assert_eq!(md, "- [x] done\n- [ ] open");

        // Bare en-todo outside a list carries its own bullet.
        let md = html_to_markdown("<en-todo checked=\"true\"/>standalone");
        assert_eq!(md, "- [x] standalone");
    }

    #[test]
    fn self_closing_enex_tags_do_not_swallow_content() {
        // XHTML-style `/>` on non-void elements must not make the parser
        // swallow the rest of the note (the reference rewrites `<a/>` and
        // `<div/>` before parsing; this generalizes).
        let md = html_to_markdown(
            "<en-note>\
             <div><en-todo checked=\"true\"/>done first</div>\
             <div><en-todo/>open second</div>\
             <div><en-media type=\"image/png\" hash=\"h1\"/>after media</div>\
             </en-note>",
        );
        assert_eq!(
            md,
            "- [x] done first\n\n- [ ] open second\n\n![](h1.png)after media"
        );

        let md = html_to_markdown("<div/>text");
        assert_eq!(md, "text");
    }

    #[test]
    fn checkbox_inputs_become_task_items() {
        let md = html_to_markdown(
            "<ul><li><input type=\"checkbox\" checked>bought</li>\
             <li><input type=\"checkbox\">waiting</li></ul>",
        );
        assert_eq!(md, "- [x] bought\n- [ ] waiting");
    }

    #[test]
    fn evernote_task_list_style_checkboxes() {
        let md = html_to_markdown(
            "<ul>\
             <li style=\"--en-checked:true;\">paid</li>\
             <li style=\"--en-checked:false;\">owed</li>\
             </ul>",
        );
        assert_eq!(md, "- [x] paid\n- [ ] owed");

        let md = html_to_markdown("<ol><li style=\"--en-checked:true;\">first</li></ol>");
        assert_eq!(md, "1. [x] first");
    }

    // ---- blocks ---------------------------------------------------------------

    #[test]
    fn nested_blockquotes_prefix_every_line() {
        let md = html_to_markdown(
            "<blockquote><p>q1</p><blockquote><p>q2</p></blockquote></blockquote>",
        );
        assert_eq!(md, "> q1\n>\n> > q2");
    }

    #[test]
    fn fenced_code_detects_lang_prefix_and_grows_fence() {
        let md = html_to_markdown("<pre><code class=\"lang-python\">x=1</code></pre>");
        assert!(md.contains("```python\nx=1\n```"));

        let md = html_to_markdown("<pre class=\"language-js\"><code>let x</code></pre>");
        assert!(md.contains("```js\nlet x\n```"));

        let md = html_to_markdown("<pre><code>a\n```\nb</code></pre>");
        assert_eq!(md, "````\na\n```\nb\n````");
    }

    // ---- evernote specifics ---------------------------------------------------

    #[test]
    fn evernote_encrypted_content_becomes_code_block() {
        let md = html_to_markdown("<en-crypt hint=\"hint text\">CIPHERDATA</en-crypt>");
        assert_eq!(
            md,
            "Encrypted content (hint: hint text):\n\n```\nCIPHERDATA\n```"
        );

        let md = html_to_markdown("<en-crypt>CIPHER</en-crypt>");
        assert!(md.starts_with("Encrypted content:"));
    }

    #[test]
    fn evernote_div_codeblock_preserves_raw_lines() {
        let md = html_to_markdown(
            "<div style=\"-en-codeblock:true;\">line1<br>line2<div>line3</div></div>",
        );
        assert_eq!(md, "```\nline1\nline2\nline3\n```");
    }

    #[test]
    fn evernote_div_codeblock_detects_language_from_style() {
        let md = html_to_markdown(
            "<div style=\"-en-codeblock:true;-en-syntaxLanguage:Rust;\">fn a</div>",
        );
        assert_eq!(md, "```rust\nfn a\n```");

        // Non-highlighting names are dropped.
        let md = html_to_markdown(
            "<div style=\"-en-codeblock:true;-en-syntaxLanguage:plaintext;\">x</div>",
        );
        assert!(md.starts_with("```\nx\n```"));
    }

    #[test]
    fn evernote_task_group_div_marker() {
        let md = html_to_markdown(
            "<div style=\"--en-task-group:true; --en-id:1234;\"><en-todo checked=\"true\"/>x</div>",
        );
        assert_eq!(md, "<ENEX-EN-V10-TASK>1234</ENEX-EN-V10-TASK>");
    }

    #[test]
    fn span_styles_map_to_bold_italic_highlight() {
        let md = html_to_markdown(
            "<p><span style=\"font-weight: bold;\">Bold</span> \
             <span style=\"font-style: italic;\">Ital</span> \
             <span style=\"font-weight: bold; font-style: italic;\">Both</span> \
             <span style=\"-evernote-highlight:true;\">Hi</span></p>",
        );
        assert_eq!(md, "**Bold** _Ital_ _**Both**_ ==Hi==");
    }

    #[test]
    fn en_media_renders_hash_links_with_callback() {
        let opts = HtmlToMarkdownOptions::default()
            .with_media_mapper(|hash, _mime| Some(format!("attachments/{hash}.png")));
        let md = html_to_markdown_with_options(
            "<en-media type=\"image/png\" hash=\"abc123\"></en-media>\
             <en-media type=\"application/pdf\" hash=\"d4e5\"></en-media>",
            &opts,
        );
        assert!(md.contains("![](attachments/abc123.png)"));
        assert!(md.contains("![](attachments/d4e5.png)"));
    }

    #[test]
    fn en_media_non_image_attachments_embed_like_the_reference() {
        // The reference writes `![[attachments/sample.pdf]]` for a PDF
        // (yarle `test-pdfAttachment`); an empty `[](...)` link has no
        // text to click and showed nothing in reading view.
        let opts = HtmlToMarkdownOptions::default()
            .with_media_mapper(|_, _| Some("attachments/my file (1).pdf".to_string()));
        let md = html_to_markdown_with_options(
            "<en-media type=\"application/pdf\" hash=\"d4e5\"></en-media>",
            &opts,
        );
        assert_eq!(md, "![](<attachments/my file \\(1\\).pdf>)");
    }

    #[test]
    fn en_media_names_with_spaces_and_parens_stay_one_destination() {
        let opts = HtmlToMarkdownOptions::default()
            .with_media_mapper(|_, _| Some("attachments/my photo (1).png".to_string()));
        let md = html_to_markdown_with_options(
            "<en-media type=\"image/png\" hash=\"abc\"></en-media>",
            &opts,
        );
        assert_eq!(md, "![](<attachments/my photo \\(1\\).png>)");
    }

    #[test]
    fn en_media_falls_back_to_rewriter_and_mime_extension() {
        let opts = HtmlToMarkdownOptions::default().with_rewriter(|u: &str| format!("files/{u}"));
        let md = html_to_markdown_with_options(
            "<en-media type=\"image/jpeg\" hash=\"bee\"></en-media>\
             <en-media type=\"weird/type\" hash=\"noext\"></en-media>",
            &opts,
        );
        assert!(md.contains("![](files/bee.jpg)"));
        assert!(md.contains("![](files/noext)"));
    }

    // ---- whitespace discipline -------------------------------------------------

    #[test]
    fn never_more_than_two_blank_lines() {
        let md = html_to_markdown(
            "<div></div><div>   </div><p>a</p><div><div><div></div></div></div><p>b</p>",
        );
        assert!(!md.contains("\n\n\n"));
        assert_eq!(md, "a\n\nb");
    }

    #[test]
    fn evernote_note_root_is_transparent() {
        let md = html_to_markdown("<en-note><h1>H</h1><p>body</p></en-note>");
        assert_eq!(md, "# H\n\nbody");
    }

    #[test]
    fn image_alt_is_escaped_and_empty_src_skipped() {
        let md = html_to_markdown("<p><img src=\"x.png\" alt=\"a [b] c\"><img alt=\"gone\"></p>");
        assert_eq!(md, "![a \\[b\\] c](x.png)");
    }

    #[test]
    fn deep_nesting_degrades_gracefully() {
        let mut html = String::from("<p>");
        for _ in 0..(MAX_DEPTH + 30) {
            html.push_str("<span>");
        }
        html.push_str("deep text");
        for _ in 0..(MAX_DEPTH + 30) {
            html.push_str("</span>");
        }
        html.push_str("</p>");
        let md = html_to_markdown(&html);
        assert_eq!(md, "deep text");
    }
}

#[cfg(test)]
#[path = "html_to_md_hostile_tests.rs"]
mod hostile_tests;
