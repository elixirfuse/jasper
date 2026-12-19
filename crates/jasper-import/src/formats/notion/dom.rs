//! DOM helpers over `markup5ever_rcdom` for the Notion HTML pipeline:
//! parsing, class/attribute selectors (the exact-match, token-match, and
//! substring-match shapes the reference CSS selectors use), parent-aware
//! element collection, tree surgery (replace / hoist / wrap), and
//! serialization back to HTML for the crate's markdown converter.

use html5ever::{Attribute, LocalName, Namespace, QualName};
use markup5ever_rcdom::{Node, NodeData, RcDom};
use std::cell::RefCell;
use std::rc::Rc;

pub type Handle = Rc<Node>;

/// Deepest element nesting kept from an export. The tree builder is
/// iterative, but every helper in this module (serialize, text collection,
/// selectors, deep_clone) recurses once per level, so a hostile page with
/// tens of thousands of nested tags overflowed the stack: an uncatchable
/// process abort. Real Notion pages nest a few dozen levels.
const MAX_NESTING: usize = 256;

/// Parse a full HTML document, pruning anything nested deeper than
/// [`MAX_NESTING`] before any recursive pass sees it.
pub fn parse_document(html: &str) -> RcDom {
    use html5ever::parse_document;
    use html5ever::tendril::TendrilSink;
    if crate::html_to_md::exceeds_html_limits(html) {
        return RcDom::default();
    }
    let dom = parse_document(RcDom::default(), Default::default()).one(html);
    prune_deep_nesting(&dom.document);
    dom
}

/// Iteratively drop children below [`MAX_NESTING`]. rcdom's node Drop is
/// itself iterative, so releasing the cut subtree is safe.
fn prune_deep_nesting(root: &Handle) {
    let mut stack: Vec<(Handle, usize)> = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth >= MAX_NESTING {
            node.children.borrow_mut().clear();
            continue;
        }
        for child in node.children.borrow().iter() {
            stack.push((child.clone(), depth + 1));
        }
    }
}

pub fn element_name(node: &Handle) -> Option<String> {
    match &node.data {
        NodeData::Element { name, .. } => Some(name.local.to_string()),
        _ => None,
    }
}

pub fn is_element(node: &Handle) -> bool {
    matches!(node.data, NodeData::Element { .. })
}

pub fn children_of(node: &Handle) -> Vec<Handle> {
    node.children.borrow().clone()
}

pub fn element_children_of(node: &Handle) -> Vec<Handle> {
    children_of(node).into_iter().filter(is_element).collect()
}

/// All text beneath a node, concatenated (no whitespace collapsing).
pub fn text_content(node: &Handle) -> String {
    let mut out = String::new();
    collect_text(node, &mut out);
    out
}

fn collect_text(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { .. } => {
            for child in children_of(node) {
                collect_text(&child, out);
            }
        }
        _ => {}
    }
}

/// Replace every child with a single text node (`innerText =` / DOM
/// `textContent =` assignment).
pub fn set_text_content(node: &Handle, text: &str) {
    node.children.borrow_mut().clear();
    node.children.borrow_mut().push(text_node(text));
}

/// Depth-first search for the first element with one of the given tags.
pub fn find_first(root: &Handle, tags: &[&str]) -> Option<Handle> {
    if is_element(root) && element_name(root).is_some_and(|n| tags.contains(&n.as_str())) {
        return Some(root.clone());
    }
    for child in children_of(root) {
        if let Some(found) = find_first(&child, tags) {
            return Some(found);
        }
    }
    None
}

/// Every element with one of the given tags, in document order.
pub fn find_all(root: &Handle, tags: &[&str]) -> Vec<Handle> {
    let mut out = Vec::new();
    collect_where(root, &mut out, &|node| {
        is_element(node) && element_name(node).is_some_and(|n| tags.contains(&n.as_str()))
    });
    out
}

/// Every element of `tag` whose class list satisfies `pred`.
pub fn find_all_where(root: &Handle, tag: &str, pred: &dyn Fn(&[String]) -> bool) -> Vec<Handle> {
    let mut out = Vec::new();
    collect_where(root, &mut out, &|node| {
        is_element(node) && element_name(node).as_deref() == Some(tag) && pred(&class_list(node))
    });
    out
}

fn collect_where(root: &Handle, out: &mut Vec<Handle>, pred: &dyn Fn(&Handle) -> bool) {
    if pred(root) {
        out.push(root.clone());
    }
    for child in children_of(root) {
        collect_where(&child, out, pred);
    }
}

/// An element and its parent, collected together (the reference uses
/// `parentElement` / `nextElementSibling` in several fixups).
pub struct Located {
    pub node: Handle,
    pub parent: Handle,
}

impl Located {
    /// The next element sibling of this node.
    pub fn next_element_sibling(&self) -> Option<Handle> {
        let siblings = self.parent.children.borrow();
        let idx = siblings.iter().position(|c| Rc::ptr_eq(c, &self.node))?;
        siblings[idx + 1..].iter().find(|c| is_element(c)).cloned()
    }

    /// Whether this node is still attached to its parent.
    pub fn is_attached(&self) -> bool {
        self.parent
            .children
            .borrow()
            .iter()
            .any(|c| Rc::ptr_eq(c, &self.node))
    }

    /// Replace this node with `replacements` in its parent's children.
    pub fn replace_with(&self, replacements: Vec<Handle>) {
        let mut siblings = self.parent.children.borrow_mut();
        let Some(idx) = siblings.iter().position(|c| Rc::ptr_eq(c, &self.node)) else {
            return;
        };
        siblings.splice(idx..=idx, replacements);
    }

    /// Remove this node from its parent.
    pub fn remove(&self) {
        self.parent
            .children
            .borrow_mut()
            .retain(|c| !Rc::ptr_eq(c, &self.node));
    }
}

/// Every element matching `pred`, with its parent, in document order.
pub fn collect_located(root: &Handle, pred: &dyn Fn(&Handle) -> bool) -> Vec<Located> {
    let mut out = Vec::new();
    collect_located_into(root, root, pred, &mut out);
    out
}

fn collect_located_into(
    node: &Handle,
    parent: &Handle,
    pred: &dyn Fn(&Handle) -> bool,
    out: &mut Vec<Located>,
) {
    if is_element(node) && pred(node) {
        out.push(Located {
            node: node.clone(),
            parent: parent.clone(),
        });
    }
    for child in children_of(node) {
        collect_located_into(&child, node, pred, out);
    }
}

// ---------------------------------------------------------------------------
// Attributes and classes
// ---------------------------------------------------------------------------

pub fn get_attr(node: &Handle, name: &str) -> Option<String> {
    if let NodeData::Element { attrs, .. } = &node.data {
        for attr in attrs.borrow().iter() {
            if attr.name.local.to_string().eq_ignore_ascii_case(name) {
                return Some(attr.value.to_string());
            }
        }
    }
    None
}

pub fn set_attr(node: &Handle, name: &str, value: &str) {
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

pub fn remove_attr(node: &Handle, name: &str) {
    if let NodeData::Element { attrs, .. } = &node.data {
        attrs
            .borrow_mut()
            .retain(|attr| !attr.name.local.to_string().eq_ignore_ascii_case(name));
    }
}

/// The element's class list, split on whitespace.
pub fn class_list(node: &Handle) -> Vec<String> {
    get_attr(node, "class")
        .map(|c| c.split_whitespace().map(|s| s.to_string()).collect())
        .unwrap_or_default()
}

pub fn has_class(node: &Handle, token: &str) -> bool {
    class_list(node).iter().any(|c| c == token)
}

// ---------------------------------------------------------------------------
// Element and text construction
// ---------------------------------------------------------------------------

pub fn element(tag: &str) -> Handle {
    Node::new(NodeData::Element {
        name: QualName::new(None, Namespace::from(""), LocalName::from(tag)),
        attrs: RefCell::default(),
        template_contents: RefCell::default(),
        mathml_annotation_xml_integration_point: false,
    })
}

pub fn element_with_class(tag: &str, class: &str) -> Handle {
    let el = element(tag);
    set_attr(&el, "class", class);
    el
}

pub fn text_node(text: &str) -> Handle {
    Node::new(NodeData::Text {
        contents: html5ever::tendril::StrTendril::from(text).into(),
    })
}

pub fn append_child(parent: &Handle, child: Handle) {
    parent.children.borrow_mut().push(child);
}

/// Deep-clone a subtree (the `cloneNode(true)` used by the callout title
/// flattening).
pub fn deep_clone(node: &Handle) -> Handle {
    match &node.data {
        NodeData::Element { name, attrs, .. } => {
            let copy = Rc::new(Node {
                parent: Default::default(),
                children: Default::default(),
                data: NodeData::Element {
                    name: name.clone(),
                    attrs: RefCell::new(attrs.borrow().clone()),
                    template_contents: RefCell::default(),
                    mathml_annotation_xml_integration_point: false,
                },
            });
            for child in children_of(node) {
                append_child(&copy, deep_clone(&child));
            }
            copy
        }
        NodeData::Text { contents } => text_node(&contents.borrow()),
        _ => element("span"),
    }
}

/// Take all children away from `node` (the caller re-homes them).
/// rcdom's `Drop for Node` recursively drains its descendants' children,
/// so a discarded node must not retain references to children that now
/// live elsewhere in the tree — taking them leaves its Drop harmless.
pub fn take_children(node: &Handle) -> Vec<Handle> {
    std::mem::take(&mut *node.children.borrow_mut())
}

/// Hoist: replace `node` with all of its children in its parent.
pub fn hoist_children(located: &Located) {
    let children = take_children(&located.node);
    located.replace_with(children);
}

/// Replace every element matching `pred` with its children (`hoistChildren`
/// over a `findAll` snapshot).
pub fn replace_elements_with_children(root: &Handle, pred: &dyn Fn(&Handle) -> bool) {
    for located in collect_located(root, pred) {
        if located.is_attached() {
            hoist_children(&located);
        }
    }
}

fn html_attribute(name: &str, value: &str) -> Attribute {
    Attribute {
        name: QualName::new(None, Namespace::from(""), LocalName::from(name)),
        value: value.to_string().into(),
    }
}

// ---------------------------------------------------------------------------
// Serialization
// ---------------------------------------------------------------------------

/// Serialize one subtree as HTML (void elements close themselves).
pub fn serialize(node: &Handle) -> String {
    let mut out = String::new();
    serialize_into(node, &mut out);
    out
}

/// The children of `node`, serialized (the `innerHTML` read).
pub fn serialize_children(node: &Handle) -> String {
    let mut out = String::new();
    for child in children_of(node) {
        serialize_into(&child, &mut out);
    }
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

fn escape_into(out: &mut String, value: &str, attribute: bool) {
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            _ => out.push(c),
        }
    }
}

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

#[cfg(test)]
mod depth_tests {
    use super::*;

    fn on_small_stack<F: FnOnce() + Send + 'static>(f: F) {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(f)
            .unwrap()
            .join()
            .expect("must not overflow the stack");
    }

    fn body(dom: &RcDom) -> Handle {
        // The Document node is not an Element, so helpers start at <body>.
        find_first(&dom.document, &["body"]).expect("html5ever always adds body")
    }

    #[test]
    fn deeply_nested_html_is_pruned_before_recursive_passes() {
        // Every helper here recurses per level; 50k nested spans aborted the
        // process with a stack overflow on a 2 MiB stack before the prune.
        on_small_stack(|| {
            let html = format!("{}x{}", "<span>".repeat(50_000), "</span>".repeat(50_000));
            let dom = parse_document(&html);
            let body = body(&dom);
            let out = serialize(&body);
            let spans = out.matches("<span>").count();
            assert!(spans > 0 && spans < MAX_NESTING, "{spans}");
            let _ = text_content(&body);
            assert!(find_all(&body, &["span"]).len() < MAX_NESTING);
            let _ = serialize(&deep_clone(&body));
        });
    }

    #[test]
    fn ordinary_nesting_survives_pruning() {
        let html = format!("{}deep text{}", "<div>".repeat(40), "</div>".repeat(40));
        let dom = parse_document(&html);
        let body = body(&dom);
        assert_eq!(text_content(&body), "deep text");
        assert_eq!(serialize(&body).matches("<div>").count(), 40);
    }
}
