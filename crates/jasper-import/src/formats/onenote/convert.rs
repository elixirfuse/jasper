//! The OneNote page conversion: the API's HTML in, markdown out (port of
//! the reference `onenote/convert.ts`, `onenote/code.ts`, and the MathML
//! handling of `convertMathML`).
//!
//! The reference mutates a parsed DOM between passes and hands the result
//! to its host's HTML-to-markdown converter; here the same passes run over
//! a [`crate::formats::notion::dom`] tree (the html5ever DOM this crate
//! already shares) and the final serialization funnels through
//! [`crate::html_to_md`].

use super::sha2;
use crate::error::{ImportError, Result};
use crate::formats::notion::dom::{self, Handle};
use crate::html_to_md::html_to_markdown;
use html5ever::tendril::StrTendril;
use markup5ever_rcdom::{NodeData, RcDom};
use std::rc::Rc;

/// A page's own content: its tags converted, its paragraphs joined.
///
/// Runs the `data-tag` pass (to-do checkboxes, OneNote tags to markdown
/// tags) over a fresh parse of `html` and joins consecutive paragraphs
/// with line breaks.
pub(crate) fn convert_page_tags(html: &str) -> String {
    let page = parse_page(html);
    convert_tags(&page.root);
    let serialized = dom::serialize(&page.root);
    join_paragraphs_with_breaks(&serialized)
}

/// The rest of the conversion, once attachments are in the page.
pub(crate) fn page_to_markdown(root: &Handle) -> String {
    unwrap_tag_spans(root);
    combine_code_blocks(root);
    styled_element_to_html(root);
    convert_internal_links(root);
    convert_mathml(root);
    remove_extra_list_item_paragraphs(root);
    escape_text_nodes(root);
    let markdown = html_to_markdown(&dom::serialize(root));
    let markdown = markdown.trim();
    let markdown = reference_shape(markdown);
    collapse_paragraph_runs(&markdown)
}

/// Unwrap tag-marker spans that carry no styling. They are OneNote's
/// semantic markers, not visual runs; their text belongs to the parent.
fn unwrap_tag_spans(root: &Handle) {
    let spans = dom::collect_located(root, &|node| {
        dom::element_name(node).as_deref() == Some("span")
            && dom::get_attr(node, "data-tag").is_some()
    });
    for span in spans {
        let unstyled = dom::get_attr(&span.node, "style").is_none();
        if unstyled && span.is_attached() {
            let children = dom::take_children(&span.node);
            span.replace_with(children);
        }
    }
}

/// Bring the shared converter's markdown to the reference converter's
/// recorded shape: nested list indentation (the crate nests by the
/// parent marker's width, the reference four spaces per level), bracket
/// and dash escaping (the crate escapes `[`, `]`, and `-` that need no
/// escape in the reference output), and the blank line a page-level line
/// break leaves after a list (the crate emits an empty line, the
/// reference a single-space one).
fn reference_shape(markdown: &str) -> String {
    let unescaped = markdown
        .replace("\\\\", "\\")
        .replace("\\[", "[")
        .replace("\\]", "]")
        .replace("\\-", "-");
    let reindented = reindent_lists(&unescaped);
    space_blank_lines_after_lists(&reindented)
}

/// Whether a line (indent stripped) starts with a list marker.
fn is_list_line(line: &str) -> bool {
    let rest = line.trim_start_matches(' ');
    if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        return true;
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return false;
    }
    let after = &rest[digits..];
    after.starts_with(". ") || after.starts_with(") ")
}

/// Four spaces of indentation per nesting level, matching the reference
/// converter.
fn reindent_lists(markdown: &str) -> String {
    // Indents of the list items the current line is nested in.
    let mut open: Vec<usize> = Vec::new();
    markdown
        .lines()
        .map(|line| {
            let text = line.trim_start_matches(' ');
            let indent = line.len() - text.len();
            if !is_list_line(line) {
                if indent == 0 && !text.is_empty() {
                    open.clear();
                }
                return line.to_string();
            }
            while open.last().is_some_and(|&outer| outer >= indent) {
                open.pop();
            }
            let level = open.len();
            open.push(indent);
            format!("{}{text}", "    ".repeat(level))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The reference leaves a one-space line where a page-level break follows
/// a list; the shared converter leaves an empty one.
fn space_blank_lines_after_lists(markdown: &str) -> String {
    let lines: Vec<&str> = markdown.split('\n').collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    for (index, line) in lines.iter().enumerate() {
        let blank = line.trim().is_empty();
        let after_list = index > 0 && is_list_line(lines[index - 1]);
        let more_comes = index + 1 < lines.len() && !lines[index + 1].trim().is_empty();
        if blank && after_list && more_comes {
            out.push(" ".to_string());
        } else {
            out.push((*line).to_string());
        }
    }
    out.join("\n")
}

/// Parse page HTML for the DOM passes. OneNote's API writes
/// `<object .../>` / `<iframe .../>` XHTML-style, which the HTML tree
/// builder would keep open and swallow the rest of the page with, so the
/// slash is stripped first.
pub(crate) fn parse_page(html: &str) -> PageDom {
    let fixed = fix_self_closing_tags(html);
    let tree = dom::parse_document(&fixed);
    // The passes and the serializer work on element subtrees; the page
    // body is the subtree that carries note content.
    let root = dom::find_first(&tree.document, &["body"]).unwrap_or_else(|| tree.document.clone());
    prune_deep_nesting(&root);
    PageDom { _tree: tree, root }
}

/// Deepest element nesting kept below a page root. html5ever builds trees
/// of any depth, and every later pass (the tag walk, the shared
/// serializer, the MathML and escape walks) recurses per level, so a page
/// of tens of thousands of nested `<span>`s overflowed the stack, an
/// uncatchable abort. No OneNote page nests anywhere near this deep.
const MAX_PAGE_NESTING: usize = 256;

/// Drops whatever sits deeper than [`MAX_PAGE_NESTING`], walking with an
/// explicit stack so the check itself cannot overflow. rcdom tears the
/// detached subtrees down iteratively.
fn prune_deep_nesting(root: &Handle) {
    let mut stack: Vec<(Handle, usize)> = vec![(root.clone(), 0)];
    while let Some((node, depth)) = stack.pop() {
        if depth >= MAX_PAGE_NESTING {
            node.children.borrow_mut().clear();
            continue;
        }
        for child in node.children.borrow().iter() {
            stack.push((child.clone(), depth + 1));
        }
    }
}

/// A parsed page: its root element and the owning tree.
///
/// rcdom nodes sever their children on drop, so every [`Handle`] taken
/// from the tree is only valid while the tree lives — callers must keep
/// this struct in scope for as long as they use `root`.
pub(crate) struct PageDom {
    /// Held for liveness only: rcdom severs children on drop.
    _tree: RcDom,
    pub root: Handle,
}

impl std::ops::Deref for PageDom {
    type Target = Handle;

    fn deref(&self) -> &Handle {
        &self.root
    }
}

// ---------------------------------------------------------------------------
// Multipart split (the reference `convertFormat`)
// ---------------------------------------------------------------------------

/// A page request's answer: HTML and InkML ink in one multipart-ish body,
/// split by the boundary named on the first line.
#[derive(Debug)]
pub(crate) struct SplitPage {
    pub html: String,
    pub inkml: String,
}

/// Split a page body into its HTML and InkML parts.
pub(crate) fn convert_format(input: &str) -> Result<SplitPage> {
    let boundary = input.split('\n').next().unwrap_or_default();
    if boundary.is_empty() {
        return Err(ImportError::InvalidData(
            "The input string is incorrect and may be missing data.".to_string(),
        ));
    }
    let mut parts: Vec<&str> = input.splitn(4, boundary).collect();
    // The first slice is the empty text before the boundary line.
    if !parts.is_empty() {
        parts.remove(0);
    }

    if parts.len() != 2 {
        return Err(ImportError::InvalidData(
            "The input string is incorrect and may be missing data.".to_string(),
        ));
    }

    let mut html = String::new();
    let mut inkml = String::new();
    for part in parts {
        let lines: Vec<&str> = part.split('\n').collect();
        let content_type_line = lines
            .iter()
            .find(|line| line.contains("Content-Type"))
            .ok_or_else(|| {
                ImportError::InvalidData(
                    "The input string is incorrect and may be missing data.".to_string(),
                )
            })?;
        let content_type = content_type_line
            .split(';')
            .next()
            .unwrap_or_default()
            .split(':')
            .nth(1)
            .ok_or_else(|| {
                ImportError::InvalidData(
                    "The input string is incorrect and may be missing data.".to_string(),
                )
            })?
            .trim();

        // The value starts after the headers (the blank line separating
        // them from the body is the second line).
        let value = lines
            .iter()
            .skip(2)
            .map(|line| line.as_ref())
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();

        if content_type == "text/html" {
            html = value;
        } else if content_type == "application/inkml+xml" {
            inkml = value;
        }
    }

    Ok(SplitPage { html, inkml })
}

// ---------------------------------------------------------------------------
// Self-closing tag fixup
// ---------------------------------------------------------------------------

/// Rewrite `<object .../>` / `<iframe .../>` into explicit open/close
/// pairs (the reference's `SELF_CLOSING_REGEX`): without it the tree
/// builder keeps the element open and swallows the rest of the page.
/// The scan stops at the first `>` of a tag, exactly like the regex it
/// replaces.
fn fix_self_closing_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let bytes = html.as_bytes();
    let mut find_gt = crate::scan::ForwardFind::new(">");
    let mut i = 0;
    while i < html.len() {
        if bytes[i] == b'<' {
            let name_start = i + 1;
            let name = tag_name_at(html, name_start);
            let lowered = name.to_ascii_lowercase();
            if matches!(lowered.as_str(), "object" | "iframe") {
                if let Some(abs_gt) = find_gt.find(html, name_start) {
                    if abs_gt > name_start && bytes[abs_gt - 1] == b'/' {
                        out.push_str(&html[i..abs_gt - 1]);
                        out.push('>');
                        out.push_str(&format!("</{lowered}>"));
                        i = abs_gt + 1;
                        continue;
                    }
                }
            }
        }
        let ch = html[i..].chars().next().unwrap_or('<');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn tag_name_at(html: &str, start: usize) -> String {
    html[start..]
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect()
}

// ---------------------------------------------------------------------------
// data-tag pass
// ---------------------------------------------------------------------------

/// Apply the `data-tag` conversions to the tree, in document order.
fn convert_tags(root: &Handle) {
    let mut chain: Vec<Handle> = Vec::new();
    walk_elements(root, &mut chain, &mut |node, ancestors| {
        let Some(tag) = dom::get_attr(node, "data-tag") else {
            return;
        };
        // A to-do tag turns into a Markdown task-list checkbox.
        if tag.contains("to-do") {
            let check = if tag == "to-do:completed" {
                "[x]"
            } else {
                "[ ]"
            };
            // A list writes the bullet itself, so a to-do that starts one
            // of its items brings only the checkbox. Anywhere else there
            // is no list to belong to, and it brings a bullet of its own.
            let bullet = if starts_list_item(node, ancestors) {
                ""
            } else {
                "- "
            };
            prepend_text(node, &format!("{bullet}{check} "));
        }
        // All other OneNote tags are already in the markdown tag format.
        else {
            for tag in tag.split(',') {
                append_text(node, &format!(" #{} ", tag.replace(':', "-")));
            }
        }
    });
}

/// Whether a tag is on the list item itself rather than somewhere in its
/// text.
///
/// OneNote marks a to-do on the item, or on the paragraph or span the
/// item starts with, so anything from the item down to the tag has to be
/// the first thing there — a tag halfway through the text is part of the
/// text. `ancestors` is the element chain including `element` itself.
fn starts_list_item(element: &Handle, ancestors: &[Handle]) -> bool {
    if dom::element_name(element).as_deref() == Some("li") {
        return true;
    }
    let mut node = element.clone();
    for parent in ancestors.iter().rev().skip(1) {
        if !starts_content(&node, parent) {
            return false;
        }
        if dom::element_name(parent).as_deref() == Some("li") {
            return true;
        }
        node = parent.clone();
    }
    false
}

/// Whether a node is the first thing in its parent, whitespace aside.
fn starts_content(node: &Handle, parent: &Handle) -> bool {
    for child in dom::children_of(parent) {
        if Rc::ptr_eq(&child, node) {
            return true;
        }
        let is_blank_text = matches!(&child.data, NodeData::Text { contents }
            if contents.borrow().trim().is_empty());
        if !is_blank_text {
            return false;
        }
    }
    false
}

/// Depth-first element walk carrying the ancestor chain (self included).
fn walk_elements(
    node: &Handle,
    chain: &mut Vec<Handle>,
    visit: &mut impl FnMut(&Handle, &[Handle]),
) {
    let is_element_node = dom::is_element(node);
    if is_element_node {
        chain.push(node.clone());
        visit(node, chain);
    }
    for child in dom::children_of(node) {
        walk_elements(&child, chain, visit);
    }
    if is_element_node {
        chain.pop();
    }
}

fn prepend_text(node: &Handle, text: &str) {
    node.children.borrow_mut().insert(0, dom::text_node(text));
}

fn append_text(node: &Handle, text: &str) {
    dom::append_child(node, dom::text_node(text));
}

// ---------------------------------------------------------------------------
// Paragraph joins
// ---------------------------------------------------------------------------

/// `(<\/p>)\s*(<p[^>]*>)` and bare `\n {2}\n` runs become `<br />` in
/// page HTML, so OneNote's one-paragraph-per-line markup converts as
/// continuous prose instead of separate blocks.
fn join_paragraphs_with_breaks(html: &str) -> String {
    rewrite_paragraph_runs(html, "<br />")
}

/// The same runs in finished markdown become single spaces.
fn collapse_paragraph_runs(markdown: &str) -> String {
    rewrite_paragraph_runs(markdown, " ")
}

/// Scan for `</p>`, optional whitespace, then `<p ...>` (replaced whole),
/// and for the literal three-character-ish `\n` + two spaces + `\n` run.
fn rewrite_paragraph_runs(text: &str, replacement: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        // `\n {2}\n`
        if bytes[i] == b'\n'
            && bytes.get(i + 1) == Some(&b' ')
            && bytes.get(i + 2) == Some(&b' ')
            && bytes.get(i + 3) == Some(&b'\n')
        {
            out.push_str(replacement);
            i += 4;
            continue;
        }
        // `</p>` + whitespace + `<p ...>`
        if text[i..].starts_with("</p>") {
            let mut j = i + 4;
            while j < text.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if text[j..].starts_with("<p") {
                let attrs_end = text[j..].find('>').map(|at| j + at + 1);
                if let Some(end) = attrs_end {
                    let attributes_ok =
                        text[j + 2..end.saturating_sub(1)].chars().all(|c| c != '>');
                    if attributes_ok {
                        out.push_str(replacement);
                        i = end;
                        continue;
                    }
                }
            }
        }
        let ch = text[i..].chars().next().unwrap_or('<');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

// ---------------------------------------------------------------------------
// Code blocks (the reference `code.ts`)
// ---------------------------------------------------------------------------

/// One CSS property from an element's inline `style` attribute.
fn style_value(node: &Handle, property: &str) -> Option<String> {
    let style = dom::get_attr(node, "style")?;
    for declaration in style.split(';') {
        let mut parts = declaration.splitn(2, ':');
        let key = parts.next().unwrap_or_default().trim();
        if key.eq_ignore_ascii_case(property) {
            return parts.next().map(|value| value.trim().to_string());
        }
    }
    None
}

/// Whether a node is a Consolas-styled element (OneNote marks its code
/// with inline styles).
fn is_code(node: &Handle) -> bool {
    matches!(style_value(node, "font-family"), Some(family)
        if family.to_ascii_lowercase().contains("consolas"))
}

fn is_br(node: &Handle) -> bool {
    dom::element_name(node).as_deref() == Some("br")
}

/// Return true iff node is a paragraph containing only code/line breaks.
fn is_paragraph_wrapping_only_code(node: &Handle) -> bool {
    dom::element_name(node).as_deref() == Some("p")
        && !dom::children_of(node).is_empty()
        && dom::children_of(node)
            .iter()
            .all(|c| is_code(c) || is_br(c))
}

/// Given code blocks in separate paragraphs that are only separated by a
/// single line break, combine them.
fn combine_code_blocks(root: &Handle) {
    fn walk(node: &Handle, depth: usize) {
        if depth > 256 || !dom::is_element(node) && !matches!(node.data, NodeData::Document) {
            return;
        }
        let old_children = dom::take_children(node);
        let mut new_children: Vec<Handle> = Vec::with_capacity(old_children.len());
        let mut i = 0;
        while i < old_children.len() {
            let child = old_children[i].clone();
            walk(&child, depth + 1);
            if is_paragraph_wrapping_only_code(&child) {
                let mut cursor = i + 1;
                while let Some(br_idx) =
                    (cursor..old_children.len()).find(|&idx| dom::is_element(&old_children[idx]))
                {
                    if !is_br(&old_children[br_idx]) {
                        break;
                    }
                    let Some(second_idx) = (br_idx + 1..old_children.len())
                        .find(|&idx| dom::is_element(&old_children[idx]))
                    else {
                        break;
                    };
                    if !is_paragraph_wrapping_only_code(&old_children[second_idx]) {
                        break;
                    }
                    // Preserve any non-element nodes between the merged elements.
                    for non_elem in &old_children[cursor..br_idx] {
                        new_children.push(non_elem.clone());
                    }
                    for non_elem in &old_children[br_idx + 1..second_idx] {
                        new_children.push(non_elem.clone());
                    }
                    let line_break = old_children[br_idx].clone();
                    let second = old_children[second_idx].clone();
                    dom::append_child(&child, line_break);
                    dom::append_child(&child, dom::element("br"));
                    for gc in dom::take_children(&second) {
                        dom::append_child(&child, gc);
                    }
                    cursor = second_idx + 1;
                }
                new_children.push(child);
                i = cursor;
            } else {
                new_children.push(child);
                i += 1;
            }
        }
        for child in new_children {
            dom::append_child(node, child);
        }
    }
    walk(root, 0);
}

// ---------------------------------------------------------------------------
// Styled elements
// ---------------------------------------------------------------------------

/// OneNote's inline styles that map onto HTML elements, checked as
/// substring matches in this order (the reference's `styleMap`).
fn style_replacement_tag(style: &str) -> Option<&'static str> {
    let style = style.to_ascii_lowercase();
    for (needle, tag) in [
        ("font-weight:bold", "b"),
        ("font-style:italic", "i"),
        ("text-decoration:underline", "u"),
        ("text-decoration:line-through", "s"),
        ("background-color", "mark"),
    ] {
        if style.contains(needle) {
            return Some(tag);
        }
    }
    None
}

/// Convert OneNote styled elements to valid HTML for proper
/// HTML-to-markdown conversion.
fn styled_element_to_html(root: &Handle) {
    fn mark_cites(node: &Handle, depth: usize) {
        if depth > 256 {
            return;
        }
        for child in dom::children_of(node) {
            if dom::element_name(&child).as_deref() == Some("cite") {
                prepend_text(&child, "> ");
                dom::append_child(&child, dom::element("br"));
            }
            mark_cites(&child, depth + 1);
        }
    }

    fn walk(node: &Handle, depth: usize) {
        if depth > 256 {
            return;
        }
        let old_children = dom::take_children(node);
        let mut new_children: Vec<Handle> = Vec::with_capacity(old_children.len());
        let mut i = 0;
        while i < old_children.len() {
            let child = old_children[i].clone();
            if !dom::is_element(&child) {
                new_children.push(child);
                i += 1;
                continue;
            }
            let name = dom::element_name(&child).unwrap_or_default();
            if is_code(&child) {
                // Find run of code/br siblings following `child`, trimming trailing brs.
                let mut run_end = i + 1;
                while run_end < old_children.len()
                    && (is_code(&old_children[run_end]) || is_br(&old_children[run_end]))
                {
                    run_end += 1;
                }
                while run_end > i + 1 && !is_code(&old_children[run_end - 1]) {
                    run_end -= 1;
                }
                let has_run = run_end > i + 1;
                let is_inline = !has_run
                    && name == "span"
                    && dom::children_of(&child)
                        .iter()
                        .all(|c| matches!(&c.data, NodeData::Text { .. }))
                    && !dom::text_content(&child).trim().contains('\n');
                if is_inline {
                    let code = dom::element("code");
                    for gc in dom::take_children(&child) {
                        dom::append_child(&code, gc);
                    }
                    walk(&code, depth + 1);
                    new_children.push(code);
                    i += 1;
                } else {
                    let pre = dom::element("pre");
                    dom::append_child(&pre, dom::text_node("```\n"));
                    for gc in dom::take_children(&child) {
                        dom::append_child(&pre, gc);
                    }
                    for sibling in &old_children[i + 1..run_end] {
                        if is_br(sibling) {
                            dom::append_child(&pre, dom::text_node("\n"));
                        } else {
                            for gc in dom::take_children(sibling) {
                                dom::append_child(&pre, gc);
                            }
                        }
                    }
                    dom::append_child(&pre, dom::text_node("\n```"));
                    walk(&pre, depth + 1);
                    new_children.push(pre);
                    i = run_end;
                }
            } else if name == "td" {
                dom::remove_attr(&child, "style");
                walk(&child, depth + 1);
                new_children.push(child);
                i += 1;
            } else {
                let style = dom::get_attr(&child, "style").unwrap_or_default();
                if let Some(tag) = style_replacement_tag(&style) {
                    let replacement = dom::element(tag);
                    for gc in dom::take_children(&child) {
                        dom::append_child(&replacement, gc);
                    }
                    walk(&replacement, depth + 1);
                    new_children.push(replacement);
                } else {
                    walk(&child, depth + 1);
                    new_children.push(child);
                }
                i += 1;
            }
        }
        for child in new_children {
            dom::append_child(node, child);
        }
    }

    // Cites do not survive HTML-to-markdown conversion as quotes, so they
    // are marked up by hand first.
    mark_cites(root, 0);
    walk(root, 0);
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

/// `onenote:` internal links keep only the page id between `#` and `&`.
fn convert_internal_links(root: &Handle) {
    for link in dom::collect_located(root, &|n| dom::element_name(n).as_deref() == Some("a")) {
        let Some(href) = dom::get_attr(&link.node, "href") else {
            continue;
        };
        if let Some(stripped) = onenote_inner_href(&href) {
            dom::set_attr(&link.node, "href", &stripped);
        }
    }
}

fn onenote_inner_href(href: &str) -> Option<String> {
    if !href.starts_with("onenote:") {
        return None;
    }
    let start = href.find('#').map(|at| at + 1).unwrap_or(href.len());
    let end = href[start..]
        .find('&')
        .map(|at| start + at)
        .unwrap_or(href.len());
    Some(href[start..end].to_string())
}

// ---------------------------------------------------------------------------
// MathML
// ---------------------------------------------------------------------------

/// Convert MathML elements to LaTeX inline math.
fn convert_mathml(root: &Handle) {
    let math_elements =
        dom::collect_located(root, &|n| dom::element_name(n).as_deref() == Some("math"));
    for item in math_elements {
        if !item.is_attached() {
            continue;
        }
        replace_non_breaking_spaces(&item.node);
        let latex = format!("${}$", latex_of_children(&item.node));
        item.replace_with(vec![dom::text_node(&latex)]);
    }
}

/// OneNote separates the words of an equation with non-breaking spaces,
/// which would otherwise drop out of the converted operators. A token
/// that is only spacing becomes an mtext space; real text gets plain
/// spaces.
fn replace_non_breaking_spaces(math_element: &Handle) {
    let tokens = dom::collect_located(math_element, &|n| dom::is_element(n));
    for token in tokens {
        if !token.is_attached() {
            continue;
        }
        let has_element_children = dom::children_of(&token.node).iter().any(dom::is_element);
        if has_element_children {
            continue;
        }
        let text = dom::text_content(&token.node);
        if !text.contains('\u{00a0}') {
            continue;
        }
        if text.trim().is_empty() {
            let space = dom::element("mtext");
            dom::append_child(&space, dom::text_node(" "));
            token.replace_with(vec![space]);
        } else {
            set_element_text(&token.node, &text.replace('\u{00a0}', " "));
        }
    }
}

/// Replace an element's children with one text node.
fn set_element_text(node: &Handle, text: &str) {
    *node.children.borrow_mut() = vec![dom::text_node(text)];
}

/// Whether a text run is already a LaTeX math expression (leave it
/// untouched by the escaping pass).
fn is_latex_math(text: &str) -> bool {
    let trimmed = text.trim();
    (trimmed.starts_with('$') && trimmed.ends_with('$'))
        || (trimmed.starts_with("$$") && trimmed.ends_with("$$"))
}

/// Escape characters which will cause problems after converting to
/// markdown.
fn escape_text_nodes(node: &Handle) {
    for child in dom::children_of(node) {
        match &child.data {
            NodeData::Text { contents } => {
                let text = contents.borrow().to_string();
                if !text.is_empty() && !is_latex_math(&text) {
                    let escaped = text.replace('<', "\\<").replace('>', "\\>");
                    if escaped != text {
                        *contents.borrow_mut() = StrTendril::from(escaped);
                    }
                }
            }
            NodeData::Element { .. } => escape_text_nodes(&child),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// List-item paragraph unwrap
// ---------------------------------------------------------------------------

/// OneNote wraps list items in an extra, marginless paragraph; unwrapping
/// keeps nested lists from growing blank lines between items.
fn remove_extra_list_item_paragraphs(root: &Handle) {
    let paragraphs = dom::collect_located(root, &|n| dom::element_name(n).as_deref() == Some("p"));
    for item in paragraphs {
        if !item.is_attached() {
            continue;
        }
        if dom::element_name(&item.parent).as_deref() != Some("li") {
            continue;
        }
        if dom::element_children_of(&item.parent)
            .first()
            .map(|first| !Rc::ptr_eq(first, &item.node))
            .unwrap_or(true)
        {
            continue;
        }
        // Zero margins: this is a wrapper, not visual spacing.
        if style_value(&item.node, "margin-top").as_deref() == Some("0pt")
            && style_value(&item.node, "margin-bottom").as_deref() == Some("0pt")
        {
            let children = dom::take_children(&item.node);
            item.replace_with(children);
        }
    }
}

// ---------------------------------------------------------------------------
// MathML to LaTeX (best-effort port of the reference's converter subset)
// ---------------------------------------------------------------------------

/// The LaTeX for an element's children, fragments joined with spaces.
fn latex_of_children(node: &Handle) -> String {
    dom::children_of(node)
        .iter()
        .map(latex_of_node)
        .filter(|piece| !piece.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn latex_of_node(node: &Handle) -> String {
    match &node.data {
        NodeData::Text { contents } => contents.borrow().to_string(),
        NodeData::Element { .. } => latex_of_element(node),
        _ => String::new(),
    }
}

fn latex_of_element(node: &Handle) -> String {
    let name = dom::element_name(node)
        .unwrap_or_default()
        .to_ascii_lowercase();
    match name.as_str() {
        // Containers: transparent.
        "math" | "mrow" | "mstyle" | "maction" | "semantics" | "mpadded" | "mphantom"
        | "menclose" | "merror" | "mtd" | "mtr" | "mtable" => latex_of_children(node),
        "mi" | "mn" | "ms" | "ci" | "cn" => dom::text_content(node),
        "mo" => latex_operator(&dom::text_content(node)),
        "mtext" => format!("\\text{{{}}}", dom::text_content(node)),
        "mspace" => "\\,".to_string(),
        "mfrac" => {
            let children = dom::element_children_of(node);
            let numerator = children.first().map(latex_of_node).unwrap_or_default();
            let denominator = children.get(1).map(latex_of_node).unwrap_or_default();
            format!("\\frac{{{numerator}}}{{{denominator}}}")
        }
        "msqrt" => format!("\\sqrt{{{}}}", latex_of_children(node)),
        "msup" => latex_script(node, "^"),
        "msub" => latex_script(node, "_"),
        "mover" => latex_script(node, "^"),
        "munder" => latex_script(node, "_"),
        "msubsup" => {
            let children = dom::element_children_of(node);
            let base = children.first().map(latex_of_node).unwrap_or_default();
            let sub = children.get(1).map(latex_of_node).unwrap_or_default();
            let sup = children.get(2).map(latex_of_node).unwrap_or_default();
            format!("{{{base}}}_{{{sub}}}^{{{sup}}}")
        }
        _ => latex_of_children(node),
    }
}

fn latex_script(node: &Handle, marker: &str) -> String {
    let children = dom::element_children_of(node);
    let base = children.first().map(latex_of_node).unwrap_or_default();
    let script = children.get(1).map(latex_of_node).unwrap_or_default();
    format!("{{{base}}}{marker}{{{script}}}")
}

/// Operator symbols the MathML converter maps onto LaTeX commands;
/// anything else passes through as its text.
fn latex_operator(text: &str) -> String {
    match text.trim() {
        "⋆" => "\\star",
        "×" | "⨯" => "\\times",
        "÷" => "\\div",
        "±" => "\\pm",
        "≤" | "≦" => "\\leq",
        "≥" | "≧" => "\\geq",
        "≠" => "\\neq",
        "≈" => "\\approx",
        "≡" => "\\equiv",
        "∞" => "\\infty",
        "∑" => "\\sum",
        "∏" => "\\prod",
        "∫" => "\\int",
        "√" => "\\sqrt",
        "∂" => "\\partial",
        "∇" => "\\nabla",
        "∈" => "\\in",
        "∉" => "\\notin",
        "⊂" => "\\subset",
        "⊃" => "\\supset",
        "⊆" => "\\subseteq",
        "⊇" => "\\supseteq",
        "∪" => "\\cup",
        "∩" => "\\cap",
        "∅" => "\\emptyset",
        "∀" => "\\forall",
        "∃" => "\\exists",
        "¬" => "\\neg",
        "∧" => "\\wedge",
        "∨" => "\\vee",
        "⊕" => "\\oplus",
        "⊗" => "\\otimes",
        "→" => "\\to",
        "←" => "\\leftarrow",
        "↔" => "\\leftrightarrow",
        "⇒" => "\\Rightarrow",
        "⇐" => "\\Leftarrow",
        "⇔" => "\\Leftrightarrow",
        "·" | "⋅" => "\\cdot",
        "…" | "⋯" => "\\dots",
        "°" => "^{\\circ}",
        "α" => "\\alpha",
        "β" => "\\beta",
        "γ" => "\\gamma",
        "δ" => "\\delta",
        "ε" => "\\epsilon",
        "ζ" => "\\zeta",
        "η" => "\\eta",
        "θ" => "\\theta",
        "ι" => "\\iota",
        "κ" => "\\kappa",
        "λ" => "\\lambda",
        "μ" => "\\mu",
        "ν" => "\\nu",
        "ξ" => "\\xi",
        "π" => "\\pi",
        "ρ" => "\\rho",
        "σ" => "\\sigma",
        "τ" => "\\tau",
        "υ" => "\\upsilon",
        "φ" => "\\phi",
        "χ" => "\\chi",
        "ψ" => "\\psi",
        "ω" => "\\omega",
        "Γ" => "\\Gamma",
        "Δ" => "\\Delta",
        "Θ" => "\\Theta",
        "Λ" => "\\Lambda",
        "Ξ" => "\\Xi",
        "Π" => "\\Pi",
        "Σ" => "\\Sigma",
        "Φ" => "\\Phi",
        "Ψ" => "\\Psi",
        "Ω" => "\\Omega",
        other => other,
    }
    .to_string()
}

// ---------------------------------------------------------------------------
// Resource identity (used by attachment naming in the importer)
// ---------------------------------------------------------------------------

/// The stable resource identity of an attachment URL: the path segment
/// after `resources/`, percent-decoded; the raw URL when it has none.
pub(crate) fn resource_id(content_location: &str) -> String {
    let Some(path) = url_path_of(content_location) else {
        return content_location.to_string();
    };
    let parts: Vec<&str> = path.split('/').collect();
    match parts.iter().rposition(|part| *part == "resources") {
        Some(at) if parts.get(at + 1).is_some_and(|id| !id.is_empty()) => {
            percent_decode(parts[at + 1])
        }
        _ => content_location.to_string(),
    }
}

/// A download-cache-stable file name for a resource: the original stem
/// plus a digest of its identity, so two notes embedding the same image
/// can agree on one file and a re-run can find its previous copy.
pub(crate) fn resource_filename(filename: &str, content_location: &str) -> String {
    let stem = match filename.rfind('.') {
        Some(at) if at > 0 => &filename[..at],
        _ => filename,
    };
    let extension = crate::util::extension_from_name(filename);
    let key = resource_key(content_location);
    match extension {
        Some(ext) => format!("{stem} {key}.{ext}"),
        None => format!("{stem} {key}"),
    }
}

fn resource_key(content_location: &str) -> String {
    let digest = sha2::digest(resource_id(content_location).as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The path portion of a URL (after scheme and authority), when the URL
/// shape is recognisable.
fn url_path_of(url: &str) -> Option<&str> {
    let after_scheme = url.find("://").map(|at| at + 3)?;
    let path_start = url[after_scheme..].find('/')? + after_scheme;
    let path_end = url[path_start..]
        .find(['?', '#'])
        .map(|at| path_start + at)
        .unwrap_or(url.len());
    Some(&url[path_start..path_end])
}

/// Percent-encode a vault path for use in a link target, the way the
/// reference's `encodeURI` does: unreserved and reserved URL characters
/// pass through, spaces and anything else become `%XX` (UTF-8).
pub(crate) fn encode_uri(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' => out.push(*byte as char),
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')' | b';' | b'/' | b'?'
            | b':' | b'@' | b'&' | b'=' | b'+' | b'$' | b',' | b'#' => out.push(*byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_recorded_fixture_pages() {
        for (name, expected_name) in [
            ("indented-lists", "indented-lists"),
            ("equation-spaces", "equation-spaces"),
        ] {
            let html = std::fs::read_to_string(format!(
                "{}/tests/fixtures/onenote/{name}.html",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let expected = std::fs::read_to_string(format!(
                "{}/tests/fixtures/onenote/expected/{expected_name}.md",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let tagged = convert_page_tags(&html);
            let page = parse_page(&tagged);
            let md = page_to_markdown(&page.root);
            assert_eq!(md, expected.trim_end(), "fixture {name}");
        }
    }

    #[test]
    fn splits_multipart_page_bodies() {
        let input = "--BatchBoundary\nContent-Type: text/html\n\n<html><body></body></html>\n--BatchBoundary\nContent-Type: application/inkml+xml\n\n<ink></ink>\n";
        let split = convert_format(input).unwrap();
        assert_eq!(split.html, "<html><body></body></html>");
        assert_eq!(split.inkml, "<ink></ink>");
    }

    #[test]
    fn crlf_bodies_split_the_same_way() {
        // The boundary is the whole first line (\r included), so CRLF
        // bodies still split into two parts; the ink part keeps the
        // trailing boundary marker, which the InkML cleaner strips.
        let input = "--BatchBoundary\r\nContent-Type: text/html\r\n\r\n<html></html>\r\n--BatchBoundary\r\nContent-Type: application/inkml+xml\r\n\r\n<ink></ink>\r\n--BatchBoundary--\r\n";
        let split = convert_format(input).unwrap();
        assert_eq!(split.html, "<html></html>");
        assert!(split.inkml.starts_with("<ink>"), "{}", split.inkml);
    }

    #[test]
    fn rejects_bodies_without_two_parts() {
        let err = convert_format("not multipart").unwrap_err();
        assert!(err.to_string().contains("incorrect"), "{err}");
    }

    #[test]
    fn fixes_self_closing_object_and_iframe() {
        assert_eq!(
            fix_self_closing_tags("<p>a</p><object data=\"x\" /><iframe src=\"y\"/><b>z</b>"),
            "<p>a</p><object data=\"x\" ></object><iframe src=\"y\"></iframe><b>z</b>"
        );
    }

    #[test]
    fn style_values_parse_from_inline_attributes() {
        let el = dom::element("span");
        dom::set_attr(
            &el,
            "style",
            "margin-top:0pt;margin-bottom:0pt;font-family:Consolas",
        );
        assert_eq!(style_value(&el, "margin-top").as_deref(), Some("0pt"));
        assert_eq!(style_value(&el, "margin-bottom").as_deref(), Some("0pt"));
        assert_eq!(style_value(&el, "font-family").as_deref(), Some("Consolas"));
        assert_eq!(style_value(&el, "color"), None);
    }

    #[test]
    fn resource_ids_come_from_the_path() {
        assert_eq!(
            resource_id("https://graph.microsoft.com/v1.0/me/onenote/resources/abc%201/$value"),
            "abc 1"
        );
        // The reference answers with whatever follows `resources` when a
        // path has it, and with the raw URL when it does not.
        assert_eq!(resource_id("https://example.com/no/resources/here"), "here");
        assert_eq!(
            resource_id("https://example.com/resources/"),
            "https://example.com/resources/"
        );
    }

    #[test]
    fn resource_filenames_are_stable_and_extensioned() {
        let url = "https://graph.microsoft.com/v1.0/me/onenote/resources/a/$value";
        let name = resource_filename("Recipes image.png", url);
        assert!(name.starts_with("Recipes image "), "{name}");
        assert!(name.ends_with(".png"), "{name}");
        let hex = name
            .trim_start_matches("Recipes image ")
            .trim_end_matches(".png");
        assert_eq!(hex.len(), 16, "{name}");
        assert!(hex.bytes().all(|b| b.is_ascii_hexdigit()), "{name}");
    }

    #[test]
    fn onenote_links_reduce_to_their_target() {
        assert_eq!(
            onenote_inner_href("onenote:https://d.office.net/p/1#section-id&base=https://x"),
            Some("section-id".to_string())
        );
        assert_eq!(onenote_inner_href("https://example.com"), None);
    }
}
