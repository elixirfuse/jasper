//! Keep rich-text HTML preprocessing over a real DOM tree.
//!
//! Keep's `textContentHtml` carries formatting as inline CSS on plain
//! `<span>` elements, plus a few semantic tags. The reference importer
//! normalizes this in the DOM before running the HTML-to-Markdown
//! converter:
//!
//! 1. [`has_keep_formatting`] decides whether the HTML carries anything
//!    the plain-text version would lose (semantics, structure, styled
//!    spans, or named links). When it does not, the caller keeps the
//!    plain text.
//! 2. [`replace_headings_with_paragraphs`] demotes headings inside
//!    checklist items, where they have no structural meaning.
//! 3. [`normalize_keep_formatting`] converts style-driven
//!    bold/italic/strike/underline into `<strong>`/`<em>`/`<del>`/`<u>`
//!    wrappers (skipping elements that already sit inside a semantic
//!    ancestor) and strips the style attributes.
//! 4. Underline has no Markdown syntax, so every outermost `<u>` is
//!    unwrapped around private-use marker text that the caller swaps
//!    back to literal `<u>`/`</u>` after the Markdown conversion.
//!
//! Finally [`serialize_children`] renders the mutated tree back to HTML
//! so it can be re-parsed by the crate converter.

use html5ever::parse_document;
use html5ever::tendril::TendrilSink;
use html5ever::{LocalName, Namespace, QualName};
use markup5ever_rcdom::{Handle, Node, NodeData, RcDom};
use std::rc::Rc;

/// Recursion guard for hand-rolled tree walks; deeper markup degrades
/// rather than overflowing the stack on hostile input.
const MAX_DEPTH: usize = 64;

const UNDERLINE_TAGS: [&str; 1] = ["u"];
pub(crate) const BOLD_ELEMENTS: [&str; 8] = ["b", "strong", "h1", "h2", "h3", "h4", "h5", "h6"];
pub(crate) const ITALIC_ELEMENTS: [&str; 2] = ["i", "em"];
pub(crate) const STRUCK_ELEMENTS: [&str; 3] = ["s", "strike", "del"];

/// Semantic/structural elements that make the rich version worth keeping.
const FORMATTING_TAGS: [&str; 22] = [
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "strong",
    "b",
    "em",
    "i",
    "u",
    "s",
    "strike",
    "del",
    "mark",
    "blockquote",
    "ul",
    "ol",
    "pre",
    "code",
    "table",
    "hr",
];

/// The inline-CSS facts a Keep `<span style="...">` can carry.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct KeepStyle {
    pub bold: bool,
    pub italic: bool,
    pub struck: bool,
    pub underline: bool,
}

impl KeepStyle {
    /// Parse a `style` attribute value. Only the properties the reference
    /// reads (`font-weight`, `font-style`, `text-decoration`) matter;
    /// weights of 600 and up count as bold.
    pub(crate) fn parse(style: &str) -> Self {
        let mut out = Self::default();
        for declaration in style.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let property = property.trim().to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            match property.as_str() {
                "font-weight" => {
                    out.bold = out.bold
                        || value == "bold"
                        || value
                            .parse::<f64>()
                            .map(|weight| weight >= 600.0)
                            .unwrap_or(false);
                }
                "font-style" => {
                    out.italic = out.italic || value == "italic" || value == "oblique";
                }
                "text-decoration" => {
                    out.struck = out.struck || value.contains("line-through");
                    out.underline = out.underline || value.contains("underline");
                }
                _ => {}
            }
        }
        out
    }

    /// Whether any of the four facts is present (the reference's
    /// `hasKeepFormatting` style check).
    fn any(self) -> bool {
        self.bold || self.italic || self.struck || self.underline
    }
}

// ---------------------------------------------------------------------------
// Parsing + DOM helpers
// ---------------------------------------------------------------------------

/// Parse a Keep HTML fragment and return its `<body>` (the fragment is
/// wrapped in a document first, so every top-level block survives).
///
/// The handle is owned together with its document: dropping an ancestor
/// node detaches the subtree's children lists, so the [`RcDom`] must
/// outlive every read of the body.
pub(crate) struct ParsedBody {
    _dom: RcDom,
    body: Handle,
}

impl std::ops::Deref for ParsedBody {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.body
    }
}

pub(crate) fn parse_body(html: &str) -> ParsedBody {
    let wrapped = format!("<html><body>{html}</body></html>");
    let dom: RcDom = parse_document(RcDom::default(), Default::default()).one(wrapped.as_str());
    let body = body_of(&dom);
    // The walks below stop or recurse per level; serialization already
    // drops what lies past MAX_DEPTH, so pruning there loses nothing more.
    crate::html_to_md::prune_deep_nesting(&body, MAX_DEPTH);
    ParsedBody { _dom: dom, body }
}

fn body_of(dom: &RcDom) -> Handle {
    for html in dom.document.children.borrow().clone() {
        for child in html.children.borrow().clone() {
            if element_name(&child).as_deref() == Some("body") {
                return child;
            }
        }
    }
    dom.document.clone()
}

pub(crate) fn element_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

pub(crate) fn children_of(node: &Handle) -> Vec<Handle> {
    node.children.borrow().clone()
}

pub(crate) fn attr(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for candidate in attrs.borrow().iter() {
            if candidate.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(candidate.value.to_string());
            }
        }
    }
    None
}

fn remove_attr(node: &Handle, name: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        attrs
            .borrow_mut()
            .retain(|a| !a.name.local.to_string().eq_ignore_ascii_case(name));
    }
}

/// Concatenated descendant text (the DOM's `textContent`).
pub(crate) fn raw_text(node: &Handle) -> String {
    let mut out = String::new();
    fn walk(node: &Handle, out: &mut String, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        if let NodeData::Text { contents } = &node.data {
            out.push_str(&contents.borrow());
        }
        for child in node.children.borrow().iter() {
            walk(child, out, depth + 1);
        }
    }
    walk(node, &mut out, 0);
    out
}

fn make_element(tag: &str) -> Handle {
    Node::new(NodeData::Element {
        name: QualName::new(
            None,
            Namespace::from("http://www.w3.org/1999/xhtml"),
            LocalName::from(tag),
        ),
        attrs: std::cell::RefCell::new(Vec::new()),
        template_contents: std::cell::RefCell::new(None),
        mathml_annotation_xml_integration_point: false,
    })
}

fn make_text(text: &str) -> Handle {
    Node::new(NodeData::Text {
        contents: std::cell::RefCell::new(text.to_string().into()),
    })
}

/// Point a node's parent cell at its new parent (the parser sets these;
/// mutations must keep them consistent for later ancestor walks).
fn set_parent(child: &Handle, parent: &Handle) {
    child.parent.set(Some(Rc::downgrade(parent)));
}

/// Wrap all current children of `element` in a fresh `tag` element
/// (the reference's `wrapContents`).
fn wrap_contents(element: &Handle, tag: &str) {
    let children = children_of(element);
    if children.is_empty() {
        return;
    }
    let wrapper = make_element(tag);
    for child in children {
        set_parent(&child, &wrapper);
        wrapper.children.borrow_mut().push(child);
    }
    element.children.borrow_mut().clear();
    element.children.borrow_mut().push(wrapper.clone());
    set_parent(&wrapper, element);
}

// ---------------------------------------------------------------------------
// Formatting detection + normalization
// ---------------------------------------------------------------------------

/// Whether the HTML carries anything worth converting (the reference's
/// `hasKeepFormatting`).
pub(crate) fn has_keep_formatting(root: &Handle) -> bool {
    fn walk(node: &Handle, depth: usize) -> bool {
        if depth > MAX_DEPTH {
            return false;
        }
        if let Some(name) = element_name(node) {
            if FORMATTING_TAGS.contains(&name.as_str()) {
                return true;
            }
            if name == "img" && attr(node, "src").is_some() {
                return true;
            }
            if name == "a" {
                if let Some(href) = attr(node, "href") {
                    // Bare Keep autolinks wrap the URL itself; the plain-text
                    // version is preferable there because named links are the
                    // only ones whose destination would be lost.
                    if raw_text(node) != href {
                        return true;
                    }
                }
            }
            if attr(node, "style")
                .map(|s| KeepStyle::parse(&s).any())
                .unwrap_or(false)
            {
                return true;
            }
        }
        node.children
            .borrow()
            .iter()
            .any(|child| walk(child, depth + 1))
    }
    walk(root, 0)
}

/// Demote every heading to a paragraph carrying the same children (used
/// inside checklist items, where a heading would become literal
/// hash-prefixed text in the Markdown item).
pub(crate) fn replace_headings_with_paragraphs(root: &Handle) {
    let mut headings: Vec<(Handle, Handle)> = Vec::new();
    collect_headings(root, &mut headings);
    for (parent, heading) in headings {
        let paragraph = make_element("p");
        for child in children_of(&heading) {
            set_parent(&child, &paragraph);
            paragraph.children.borrow_mut().push(child);
        }
        // Detach the heading before it leaves the tree: an rcdom node's
        // Drop takes its children lists, which would strip the contents
        // just moved into the paragraph.
        heading.children.borrow_mut().clear();
        let mut siblings = parent.children.borrow_mut();
        if let Some(pos) = siblings.iter().position(|c| Rc::ptr_eq(c, &heading)) {
            siblings.splice(pos..pos + 1, std::iter::once(paragraph.clone()));
            set_parent(&paragraph, &parent);
        }
    }
}

fn collect_headings(node: &Handle, out: &mut Vec<(Handle, Handle)>) {
    if element_name(node).is_some() {
        for child in children_of(node) {
            if let Some(name) = element_name(&child) {
                if matches!(name.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6") {
                    out.push((node.clone(), child.clone()));
                }
            }
            collect_headings(&child, out);
        }
    }
}

/// Convert style-driven formatting into semantic wrappers and strip the
/// style attributes (the reference's `normalizeKeepFormatting`, minus the
/// underline-marker step the caller does per `<u>` below).
pub(crate) fn normalize_keep_formatting(root: &Handle) {
    fn walk(node: &Handle, chain: &mut Vec<String>) {
        if chain.len() > MAX_DEPTH {
            return;
        }
        for child in children_of(node) {
            let Some(name) = element_name(&child) else {
                continue;
            };
            if let Some(style) = attr(&child, "style") {
                let parsed = KeepStyle::parse(&style);
                chain.push(name);
                let has = |tags: &[&str]| chain.iter().any(|n| tags.contains(&n.as_str()));
                if parsed.bold && !has(&BOLD_ELEMENTS) {
                    wrap_contents(&child, "strong");
                }
                if parsed.italic && !has(&ITALIC_ELEMENTS) {
                    wrap_contents(&child, "em");
                }
                if parsed.struck && !has(&STRUCK_ELEMENTS) {
                    wrap_contents(&child, "del");
                }
                if parsed.underline && !has(&UNDERLINE_TAGS) {
                    wrap_contents(&child, "u");
                }
                remove_attr(&child, "style");
                walk(&child, chain);
                chain.pop();
            } else {
                chain.push(name);
                walk(&child, chain);
                chain.pop();
            }
        }
    }
    let mut chain = Vec::new();
    walk(root, &mut chain);
}

/// Flatten every `<span>` left after style normalization. Keep's spans
/// are pure styling carriers (their `style` attributes are gone by this
/// point), and the crate converter keeps inter-element whitespace intact
/// around bare inline tags but not around transparent containers.
pub(crate) fn unwrap_spans(root: &Handle) {
    fn walk(node: &Handle, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        for child in children_of(node) {
            let is_span = element_name(&child).as_deref() == Some("span");
            walk(&child, depth + 1);
            if is_span {
                let grandchildren = children_of(&child);
                {
                    // Detach before splicing: dropping the span would
                    // otherwise steal its (now re-parented) children.
                    child.children.borrow_mut().clear();
                }
                let mut siblings = node.children.borrow_mut();
                if let Some(pos) = siblings.iter().position(|c| Rc::ptr_eq(c, &child)) {
                    for grandchild in &grandchildren {
                        set_parent(grandchild, node);
                    }
                    siblings.splice(pos..pos + 1, grandchildren);
                }
            }
        }
    }
    walk(root, 0);
}

/// Replace every outermost `<u>` element with marker text around its
/// children. Markdown has no underline syntax; the caller turns the
/// markers back into literal `<u>`/`</u>` tags after conversion.
pub(crate) fn unwrap_underlines_with_markers(root: &Handle, start: &str, end: &str) {
    let mut underlines: Vec<(Handle, Handle)> = Vec::new();
    collect_outer_underlines(root, false, &mut underlines);
    for (parent, element) in underlines {
        {
            let mut kids = element.children.borrow_mut();
            kids.insert(0, make_text(start));
            kids.push(make_text(end));
        }
        let grandchildren = children_of(&element);
        // Detach the element before it leaves the tree (its Drop would
        // otherwise take the re-parented children's contents).
        element.children.borrow_mut().clear();
        let mut siblings = parent.children.borrow_mut();
        if let Some(pos) = siblings.iter().position(|c| Rc::ptr_eq(c, &element)) {
            for grandchild in &grandchildren {
                set_parent(grandchild, &parent);
            }
            siblings.splice(pos..pos + 1, grandchildren);
        }
    }
}

fn collect_outer_underlines(node: &Handle, inside_u: bool, out: &mut Vec<(Handle, Handle)>) {
    for child in children_of(node) {
        match element_name(&child) {
            Some(name) => {
                let is_u = name == "u";
                if is_u && !inside_u {
                    // Nested underlines flow through the outer one's markers.
                    out.push((node.clone(), child.clone()));
                }
                collect_outer_underlines(&child, inside_u || is_u, out);
            }
            None => collect_outer_underlines(&child, inside_u, out),
        }
    }
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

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

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

fn escape_attr(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
    out
}

/// Serialize the children of `root` back to an HTML fragment.
pub(crate) fn serialize_children(root: &Handle) -> String {
    fn walk(node: &Handle, out: &mut String, depth: usize) {
        if depth > MAX_DEPTH {
            return;
        }
        match &node.data {
            NodeData::Text { contents } => out.push_str(&escape_text(&contents.borrow())),
            NodeData::Element { name, attrs, .. } => {
                let tag = name.local.to_string();
                out.push('<');
                out.push_str(&tag);
                for attribute in attrs.borrow().iter() {
                    out.push(' ');
                    out.push_str(&attribute.name.local);
                    out.push_str("=\"");
                    out.push_str(&escape_attr(&attribute.value));
                    out.push('"');
                }
                out.push('>');
                if is_void_tag(&tag) {
                    return;
                }
                for child in children_of(node) {
                    walk(&child, out, depth + 1);
                }
                out.push_str("</");
                out.push_str(&tag);
                out.push('>');
            }
            NodeData::Comment { contents } => {
                out.push_str("<!--");
                out.push_str(contents);
                out.push_str("-->");
            }
            _ => {
                for child in children_of(node) {
                    walk(&child, out, depth + 1);
                }
            }
        }
    }
    let mut out = String::new();
    for child in children_of(root) {
        walk(&child, &mut out, 0);
    }
    out
}

#[cfg(test)]
#[path = "html_keep_tests.rs"]
mod tests;
