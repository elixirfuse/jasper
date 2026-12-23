//! One exported page → markdown (port of `convert-to-md.ts`).
//!
//! The reference pipeline reshapes the page DOM before converting it:
//! internal links become wikilink spans, the property table becomes
//! frontmatter, callouts/bookmarks/equations become their markdown
//! equivalents, toggle headings unwrap, Notion's per-item lists merge,
//! checkboxes materialize, and the table of contents becomes a list.
//! This port mirrors that order over the same DOM helpers, then hands the
//! reshaped body to the crate's HTML-to-Markdown converter.
//!
//! Three constructs the reference injects as raw text the converter would
//! otherwise escape (callout markers, bookmark callouts, LaTeX equations)
//! travel through placeholder tokens here and are substituted into the
//! final markdown afterwards; the visible output matches the reference,
//! apart from the deviations listed in the crate's `AGENTS.md`.

use crate::formats::notion::dates::{notion_date_values, NotionDateParser, NotionDateValue};
use crate::formats::notion::dom as dom_help;
use crate::formats::notion::dom::Handle;
use crate::formats::notion::info::{get_path_for_file, NotionResolverInfo, PathEntry};
use crate::formats::notion::passes::{expand_tokens, new_token, outside_code};
use crate::formats::notion::utils::{
    decode_uri, escape_hashtags, fix_double_backslash, get_notion_id, preserve_bare_url_links,
    strip_notion_id, strip_parent_directories,
};
use crate::html_to_md::{html_to_markdown, html_to_markdown_with_options, HtmlToMarkdownOptions};
use markup5ever_rcdom::NodeData;
use serde_json::Value;
use std::rc::Rc;

/// Why one page conversion failed.
#[derive(Debug, Clone, PartialEq)]
pub enum ConvertError {
    /// `div.page-body` is missing: an index or cover page, not a page.
    NoPageBody,
    /// Anything else (parse-shaped surprises); reported per file.
    Other(String),
}

impl std::fmt::Display for ConvertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConvertError::NoPageBody => write!(f, "page body was not found"),
            ConvertError::Other(msg) => write!(f, "{msg}"),
        }
    }
}

impl ConvertError {
    /// Whether the caller should report a skip rather than a failure.
    pub fn is_no_page_body(&self) -> bool {
        matches!(self, ConvertError::NoPageBody)
    }
}

/// A database column warning: `(message, key)` — the key identifies the
/// property and kind, so callers report a column once.
pub type NotionWarning<'a> = dyn FnMut(&str, &str) + 'a;

/// Convert one exported page to markdown (frontmatter included).
/// `page_path` is the page's own path in the export: its links are relative
/// to it.
pub fn convert_html_to_markdown(
    info: &NotionResolverInfo,
    page_path: &str,
    text: &str,
    year: Option<i32>,
    on_warning: &mut NotionWarning,
) -> Result<String, ConvertError> {
    let dom = dom_help::parse_document(text);
    info.date_parser.observe(&dom.document);

    // The page body div; everything else on the page (headers, covers) is
    // ignored.
    let body = find_first_match(&dom.document, &|node| {
        dom_help::element_name(node).as_deref() == Some("div")
            && dom_help::get_attr(node, "class").as_deref() == Some("page-body")
    })
    .ok_or(ConvertError::NoPageBody)?;

    let mut tokens: Vec<String> = Vec::new();

    let notion_links = get_notion_links(info, page_path, &body, false);
    convert_links_to_wikilinks(info, notion_links, true);

    // Insertion order is kept (the reference recordings rely on it).
    let mut front_matter: Vec<(String, Value)> = Vec::new();
    if let Some(raw_properties) = find_properties_table(&dom.document) {
        let property_links = get_notion_links(info, page_path, &raw_properties, true);
        convert_links_to_wikilinks(info, property_links, false);
        // YAML only takes raw URLs.
        convert_html_links_to_urls(&raw_properties);

        for row in dom_help::element_children_of(&raw_properties) {
            if dom_help::element_name(&row).as_deref() != Some("tr") {
                continue;
            }
            if let Some(property) = parse_property(&row, &info.date_parser, on_warning, year) {
                let mut title = property.title;
                let mut content = property.content;
                if title == "Tags" {
                    title = "tags".to_string();
                    match &mut content {
                        Value::String(text) => *text = text.replace(' ', "-"),
                        Value::Array(items) => {
                            for item in items.iter_mut() {
                                if let Value::String(text) = item {
                                    *text = text.replace(' ', "-");
                                }
                            }
                        }
                        _ => {}
                    }
                }
                // A repeated property title overwrites, like the
                // reference's object assignment.
                front_matter.retain(|(existing, _)| existing != &title);
                front_matter.push((title, content));
            }
        }
    }

    fix_format_tags(&body);
    fix_notion_bookmarks(&body, &mut tokens);
    // fixEquations must come before fixNotionCallouts.
    fix_equations(&body, &mut tokens);
    strip_link_formatting(&body);
    fix_notion_callouts(&body, &mut tokens);
    encode_newlines_to_br(&body);
    fix_notion_dates(&body);

    // Wrapper elements Notion throws in which would mess up the markdown.
    dom_help::replace_elements_with_children(&body, &|node| {
        dom_help::element_name(node).as_deref() == Some("div")
            && dom_help::class_list(node).iter().any(|c| c == "indented")
    });
    dom_help::replace_elements_with_children(&body, &|node| {
        dom_help::element_name(node).as_deref() == Some("details")
    });
    fix_toggle_headings(&body);
    unwrap_notion_list_wrappers(&body);
    fix_notion_lists(&body, "ul");
    fix_notion_lists(&body, "ol");
    fix_mermaid_codeblock(&body);

    add_checkboxes(&body);
    format_table_of_contents(&body);
    format_databases(&body);

    let mut markdown_body = html_to_markdown_with_options(
        &dom_help::serialize_children(&body),
        &HtmlToMarkdownOptions::default(),
    );

    // Code and the placeholder constructs (equations above all) are not
    // prose: unescaping `\\[` or escaping `#` there changes what they say.
    markdown_body = outside_code(&markdown_body, |prose| {
        fix_double_backslash(&escape_hashtags(&unescape_markdown_brackets(prose)))
    });

    // Substitute the placeholder constructs with their markdown.
    markdown_body = expand_tokens(&markdown_body, &tokens);

    if info.single_line_breaks {
        markdown_body = collapse_blank_lines_outside_quotes(&markdown_body);
    }

    markdown_body = preserve_bare_url_links(&markdown_body);

    // The page description sits above the body; the reference prepends it.
    let description = find_first_match(&dom.document, &|node| {
        dom_help::element_name(node).as_deref() == Some("p")
            && dom_help::get_attr(node, "class")
                .unwrap_or_default()
                .contains("page-description")
    })
    .map(|node| dom_help::text_content(&node));
    if let Some(description) = description {
        if !description.trim().is_empty() {
            markdown_body = format!("{description}\n\n{markdown_body}");
        }
    }

    Ok(format!(
        "{}{}",
        serialize_front_matter(&front_matter),
        markdown_body
    ))
}

/// Frontmatter in property order (the crate map loses insertion order).
fn serialize_front_matter(entries: &[(String, Value)]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let yaml = crate::yaml::Yaml::Map(
        entries
            .iter()
            .map(|(key, value)| (key.clone(), crate::yaml::Yaml::from_json(value.clone())))
            .collect(),
    );
    format!("---\n{}\n---\n", crate::yaml::emit_document(&yaml))
}

fn find_first_match(root: &Handle, pred: &dyn Fn(&Handle) -> bool) -> Option<Handle> {
    if dom_help::is_element(root) && pred(root) {
        return Some(root.clone());
    }
    for child in dom_help::children_of(root) {
        if let Some(found) = find_first_match(&child, pred) {
            return Some(found);
        }
    }
    None
}

fn find_properties_table(root: &Handle) -> Option<Handle> {
    let table = find_first_match(root, &|node| {
        dom_help::element_name(node).as_deref() == Some("table")
            && dom_help::get_attr(node, "class").as_deref() == Some("properties")
    })?;
    dom_help::element_children_of(&table)
        .into_iter()
        .find(|child| dom_help::element_name(child).as_deref() == Some("tbody"))
}

// ---------------------------------------------------------------------------
// Property rows → frontmatter
// ---------------------------------------------------------------------------

/// The property-type groups the reference maps, in its mapping order.
fn property_kind(notion_type: Option<&str>) -> Option<&'static str> {
    const GROUPS: [(&str, &[&str]); 5] = [
        ("checkbox", &["checkbox"]),
        ("date", &["created_time", "last_edited_time", "date"]),
        ("list", &["file", "multi_select", "relation"]),
        ("number", &["number", "auto_increment_id"]),
        (
            "text",
            &[
                "email",
                "person",
                "phone_number",
                "place",
                "text",
                "url",
                "status",
                "select",
                "formula",
                "rollup",
                "last_edited_by",
                "created_by",
            ],
        ),
    ];
    let notion_type = notion_type?;
    GROUPS
        .iter()
        .find(|(_, members)| members.contains(&notion_type))
        .map(|(kind, _)| *kind)
}

struct ParsedProperty {
    title: String,
    content: Value,
}

fn parse_property(
    row: &Handle,
    dates_parser: &NotionDateParser,
    on_warning: &mut NotionWarning,
    year: Option<i32>,
) -> Option<ParsedProperty> {
    let notion_type = dom_help::class_list(row).iter().find_map(|class| {
        class
            .strip_prefix("property-row-")
            .filter(|rest| !rest.is_empty())
            .map(|rest| rest.to_string())
    });

    let cells: Vec<Handle> = dom_help::element_children_of(row);
    if cells.len() < 2 {
        return None;
    }
    let title = html_to_markdown(&dom_help::text_content(&cells[0]))
        .trim()
        .to_string();
    let body_cell = &cells[1];

    let mut kind = property_kind(notion_type.as_deref());
    if kind.is_none() {
        kind = Some("text");
        let shown = notion_type
            .clone()
            .unwrap_or_else(|| dom_help::get_attr(row, "class").unwrap_or_default());
        on_warning(
            &format!("Unknown property type \"{shown}\" for \"{title}\"; imported as text."),
            &format!("type:{title}"),
        );
    }
    let kind = kind.unwrap();

    let content: Value = match kind {
        // checkbox-on: checked; checkbox-off: unchecked.
        "checkbox" => Value::Bool(dom_help::serialize_children(body_cell).contains("checkbox-on")),
        "number" => parse_number_property(&dom_help::text_content(body_cell)),
        "date" => {
            fix_notion_dates(body_cell);
            let times = dom_help::find_all(body_cell, &["time"]);
            let values: Vec<NotionDateValue> = if times.is_empty() {
                vec![NotionDateValue {
                    text: dom_help::text_content(body_cell).trim().to_string(),
                    ..Default::default()
                }]
            } else {
                times.iter().flat_map(notion_date_values).collect()
            };
            if values
                .iter()
                .all(|v| v.text.trim().is_empty() && v.datetime.is_none())
            {
                return None;
            }
            let dates: Vec<Option<crate::formats::notion::dates::WallClock>> =
                values.iter().map(|v| dates_parser.parse(v, year)).collect();
            if dates.iter().any(|d| d.is_none()) {
                // Keep the entire original range if either endpoint cannot
                // be read.
                let raw = dom_help::text_content(body_cell);
                on_warning(
                    &format!("Unparsed date \"{raw}\" for \"{title}\"; Kept its value as text."),
                    &format!("date:{title}"),
                );
                Value::String(raw)
            } else {
                Value::String(
                    dates
                        .iter()
                        .filter_map(|d| d.as_ref())
                        .map(|clock| clock.format())
                        .collect::<Vec<_>>()
                        .join(" - "),
                )
            }
        }
        "list" => {
            // Links were replaced by text nodes above, so an `<a>` directly
            // in the cell is no longer an element.
            let items: Vec<Value> = dom_help::children_of(body_cell)
                .iter()
                .map(|child| match &child.data {
                    NodeData::Text { contents } => contents
                        .borrow()
                        .trim_matches(|c: char| c == ',' || c.is_whitespace())
                        .to_string(),
                    _ => dom_help::text_content(child),
                })
                .filter(|text| !text.is_empty())
                .map(Value::String)
                .collect();
            if items.is_empty() {
                return None;
            }
            Value::Array(items)
        }
        _ => {
            replace_line_breaks(body_cell, "\n");
            let text = dom_help::text_content(body_cell);
            let text = text.trim_end_matches('\n');
            if text.is_empty() {
                return None;
            }
            Value::String(text.to_string())
        }
    };

    Some(ParsedProperty { title, content })
}

/// Put `text` where the `<br>`s below `root` are.
fn replace_line_breaks(root: &Handle, text: &str) {
    for br in elements_of(root, "br") {
        br.replace_with(vec![dom_help::text_node(text)]);
    }
}

/// `Number(text)` semantics for the values Notion writes: blank reads as
/// zero, formatted numbers stay text.
fn parse_number_property(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::from(0);
    }
    // Shaped strings (`R$67.3`, `$1,234.56`, `15%`) do not coerce.
    if trimmed
        .chars()
        .any(|c| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
    {
        return Value::String(trimmed.to_string());
    }
    match trimmed.parse::<f64>() {
        Ok(value) if value.is_finite() => {
            if value.fract() == 0.0 && value.abs() < 9.0e15 {
                Value::from(value as i64)
            } else {
                Value::from(value)
            }
        }
        _ => Value::String(trimmed.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Links
// ---------------------------------------------------------------------------

/// One internal link found in the export, classified like the reference's
/// `getNotionLinks`.
enum NotionLink {
    Relation {
        id: String,
        a: Handle,
        parent: Handle,
        in_table: bool,
    },
    Attachment {
        path: String,
        a: Handle,
        parent: Handle,
    },
    TocItem {
        a: Handle,
        parent: Handle,
    },
}

impl NotionLink {
    fn anchor(&self) -> &Handle {
        match self {
            NotionLink::Relation { a, .. }
            | NotionLink::Attachment { a, .. }
            | NotionLink::TocItem { a, .. } => a,
        }
    }

    fn parent(&self) -> &Handle {
        match self {
            NotionLink::Relation { parent, .. }
            | NotionLink::Attachment { parent, .. }
            | NotionLink::TocItem { parent, .. } => parent,
        }
    }
}

fn get_notion_links(
    info: &NotionResolverInfo,
    page_path: &str,
    root: &Handle,
    in_table: bool,
) -> Vec<NotionLink> {
    let mut links = Vec::new();
    collect_notion_links(info, page_path, root, in_table, &mut links);
    links
}

/// Depth-first collection carrying whether any ancestor is a `table`
/// (relation links inside tables escape their pipe).
fn collect_notion_links(
    info: &NotionResolverInfo,
    page_path: &str,
    node: &Handle,
    in_table: bool,
    links: &mut Vec<NotionLink>,
) {
    for child in dom_help::children_of(node) {
        if !dom_help::is_element(&child) {
            continue;
        }
        let name = dom_help::element_name(&child).unwrap_or_default();
        let child_in_table = in_table || name == "table";
        if name == "a" {
            let href = dom_help::get_attr(&child, "href").unwrap_or_default();
            let decoded = strip_parent_directories(&decode_uri(&href));
            let id = get_notion_id(&decoded);
            let attachment = info.attachment_for_link(page_path, &href);

            if let (Some(id), true) = (&id, decoded.ends_with(".html")) {
                links.push(NotionLink::Relation {
                    id: id.clone(),
                    a: child.clone(),
                    parent: node.clone(),
                    in_table,
                });
            } else if let Some(attachment) = attachment {
                links.push(NotionLink::Attachment {
                    path: attachment.path.clone(),
                    a: child.clone(),
                    parent: node.clone(),
                });
            } else if id.is_some()
                && decoded.starts_with('#')
                && dom_help::class_list(node)
                    .iter()
                    .any(|c| c == "table_of_contents-item")
            {
                links.push(NotionLink::TocItem {
                    a: child.clone(),
                    parent: node.clone(),
                });
            }
            continue;
        }
        collect_notion_links(info, page_path, &child, child_in_table, links);
    }
}

/// Rewrite the collected links into wikilink text nodes.
fn convert_links_to_wikilinks(info: &NotionResolverInfo, links: Vec<NotionLink>, embed: bool) {
    for link in links {
        let content = match &link {
            NotionLink::Relation {
                id, a, in_table, ..
            } => match info.page(id) {
                None => {
                    // Missing relation data: link by the stripped file
                    // name (the reference logs a console warning here).
                    let href = dom_help::get_attr(a, "href").unwrap_or_default();
                    let basename = decode_uri(&href)
                        .rsplit('/')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    format!("[[{}]]", strip_notion_id(&basename))
                }
                Some(page) => {
                    if page.full_link_path_needed {
                        // An earlier import's note may have been moved, so
                        // its own path counts, not the export's.
                        let entry = PathEntry {
                            path: &page.path,
                            parent_ids: &page.parent_ids,
                        };
                        let planned = format!("{}{}", get_path_for_file(info, entry), page.title);
                        let target = match page.earlier_path.as_deref() {
                            Some(path) if !path.ends_with(&format!("/{planned}.md")) => {
                                path.strip_suffix(".md").unwrap_or(path).to_string()
                            }
                            _ => planned,
                        };
                        format!(
                            "[[{}{}|{}]]",
                            target,
                            if *in_table { "\\" } else { "" },
                            page.title
                        )
                    } else {
                        format!("[[{title}]]", title = page.title)
                    }
                }
            },
            NotionLink::Attachment { path, .. } => {
                let Some(attachment) = info.attachment(path) else {
                    // Missing attachment data: the reference warns and
                    // leaves the link untouched.
                    continue;
                };
                let name = &attachment.name_with_extension;
                let target = if attachment.full_link_path_needed {
                    format!("{}{}|{}", attachment.target_parent_folder, name, name)
                } else {
                    name.clone()
                };
                format!("{}[[{}]]", if embed { "!" } else { "" }, target)
            }
            NotionLink::TocItem { a, .. } => {
                // Trailing space required in case the text ends with ']'.
                let text = dom_help::text_content(a);
                let suffix = if text.ends_with(']') { " " } else { "" };
                format!("[[#{text}{suffix}]]")
            }
        };

        // A text node keeps the surrounding inline whitespace the way the
        // reference converter does; brackets are un-escaped in the
        // post-pass below.
        let text = dom_help::text_node(&content);
        let located = dom_help::Located {
            node: link.anchor().clone(),
            parent: link.parent().clone(),
        };
        located.replace_with(vec![text]);
    }
}

/// Property-table links become their raw hrefs (YAML takes plain URLs).
fn convert_html_links_to_urls(root: &Handle) {
    let anchors =
        dom_help::collect_located(root, &|n| dom_help::element_name(n).as_deref() == Some("a"));
    for located in anchors {
        let text =
            dom_help::text_node(&dom_help::get_attr(&located.node, "href").unwrap_or_default());
        located.replace_with(vec![text]);
    }
}

// ---------------------------------------------------------------------------
// DOM fixups
// ---------------------------------------------------------------------------

/// Nested/adjacent/br-damaged formatting tags (`strong`, `em`, `mark`,
/// `del`) are normalized in the reference's order.
fn fix_format_tags(body: &Handle) {
    const TAGS: [&str; 4] = ["strong", "em", "mark", "del"];
    for tag in TAGS {
        replace_nested_tags(body, tag);
    }
    for tag in TAGS {
        merge_adjacent_tags(body, tag);
    }
    for tag in TAGS {
        strip_leading_br(body, tag, None);
    }
    for tag in TAGS {
        split_brs_in_formatting(body, tag);
    }
}

fn elements_of(body: &Handle, tag: &str) -> Vec<dom_help::Located> {
    dom_help::collect_located(body, &|n| dom_help::element_name(n).as_deref() == Some(tag))
}

fn replace_nested_tags(body: &Handle, tag: &str) {
    for located in elements_of(body, tag) {
        if !located.is_attached() {
            continue;
        }
        if dom_help::element_name(&located.parent).as_deref() == Some(tag) {
            continue;
        }
        // Descendants only (the reference's `el.find`): the element itself
        // matches `tag`, and hoisting it into itself emptied it and looped.
        let is_tag = |n: &Handle| dom_help::element_name(n).as_deref() == Some(tag);
        while let Some(nested) = dom_help::children_of(&located.node)
            .iter()
            .find_map(|child| find_first_match(child, &is_tag))
        {
            let Some(nested_located) =
                dom_help::collect_located(&located.node, &|n| Rc::ptr_eq(n, &nested))
                    .into_iter()
                    .next()
            else {
                break;
            };
            // Unwrap the nested same-tag element where it stands.
            dom_help::hoist_children(&nested_located);
        }
    }
}

fn merge_adjacent_tags(body: &Handle, tag_name: &str) {
    let upper = tag_name.to_uppercase();
    for located in elements_of(body, tag_name) {
        if !located.is_attached() {
            continue;
        }
        loop {
            let siblings = located.parent.children.borrow().clone();
            let Some(idx) = siblings.iter().position(|c| Rc::ptr_eq(c, &located.node)) else {
                break;
            };
            // A subsequent same-tag sibling, with optional whitespace text
            // between (the `</tag>( *)<tag>` shape).
            let mut scan = idx + 1;
            let mut whitespace: Option<Handle> = None;
            if let Some(next) = siblings.get(scan) {
                if let NodeData::Text { contents } = &next.data {
                    let text = contents.borrow();
                    if !text.is_empty() && text.chars().all(|c| c == ' ') {
                        whitespace = Some(next.clone());
                        scan += 1;
                    }
                }
            }
            let Some(next) = siblings.get(scan) else {
                break;
            };
            let next_name = dom_help::element_name(next).unwrap_or_default();
            if next_name.to_uppercase() != upper {
                break;
            }
            // Move the whitespace text, then the next tag's children,
            // into this tag; then drop the next tag.
            if let Some(ws) = whitespace {
                if let NodeData::Text { contents } = &ws.data {
                    dom_help::append_child(&located.node, dom_help::text_node(&contents.borrow()));
                }
            }
            for child in dom_help::take_children(next) {
                dom_help::append_child(&located.node, child);
            }
            let next_clone = next.clone();
            located
                .parent
                .children
                .borrow_mut()
                .retain(|c| !Rc::ptr_eq(c, &next_clone));
        }
    }
}

/// Leading `<br>` artifacts before formatting tags and equations.
fn strip_leading_br(body: &Handle, tag: &str, class_token: Option<&str>) {
    for located in dom_help::collect_located(body, &|n| {
        let tag_ok = dom_help::element_name(n).as_deref() == Some(tag);
        let class_ok = match class_token {
            Some(token) => dom_help::class_list(n).iter().any(|c| c == token),
            None => true,
        };
        tag_ok && class_ok
    }) {
        let siblings = located.parent.children.borrow().clone();
        let Some(idx) = siblings.iter().position(|c| Rc::ptr_eq(c, &located.node)) else {
            continue;
        };
        if idx > 0 && dom_help::element_name(&siblings[idx - 1]).as_deref() == Some("br") {
            let br = siblings[idx - 1].clone();
            located
                .parent
                .children
                .borrow_mut()
                .retain(|c| !Rc::ptr_eq(c, &br));
        }
    }
}

fn split_brs_in_formatting(body: &Handle, tag_name: &str) {
    for located in elements_of(body, tag_name) {
        if !located.is_attached() {
            continue;
        }
        // Check before taking the children out: a tag without a direct
        // `<br>` is left as it is.
        let has_direct_br = dom_help::children_of(&located.node)
            .iter()
            .any(|c| dom_help::element_name(c).as_deref() == Some("br"));
        if !has_direct_br {
            continue;
        }
        let children = dom_help::take_children(&located.node);
        let mut replacement: Vec<Handle> = Vec::new();
        let mut current = dom_help::element(tag_name);
        for child in children {
            if dom_help::element_name(&child).as_deref() == Some("br") {
                if !current.children.borrow().is_empty() {
                    replacement.push(current);
                }
                replacement.push(child);
                current = dom_help::element(tag_name);
            } else {
                dom_help::append_child(&current, child);
            }
        }
        if !current.children.borrow().is_empty() {
            replacement.push(current);
        }
        located.replace_with(replacement);
    }
}

/// A placeholder that stands as a paragraph of its own. As bare text it
/// joined the line before it (`- item$$..$$`).
fn block_token(tokens: &mut Vec<String>, replacement: String) -> Handle {
    let paragraph = dom_help::element("p");
    let token = new_token(tokens, replacement);
    dom_help::append_child(&paragraph, dom_help::text_node(&token));
    paragraph
}

/// Notion bookmarks are a box of images and description; simplified into
/// an `info` callout.
fn fix_notion_bookmarks(body: &Handle, tokens: &mut Vec<String>) {
    let bookmarks = dom_help::collect_located(body, &|n| {
        let classes = dom_help::class_list(n);
        dom_help::element_name(n).as_deref() == Some("a")
            && classes.iter().any(|c| c == "bookmark")
            && classes.iter().any(|c| c == "source")
    });
    for located in bookmarks {
        let bookmark = &located.node;
        let link = dom_help::get_attr(bookmark, "href").unwrap_or_default();
        let title = find_first_match(bookmark, &|n| {
            dom_help::element_name(n).as_deref() == Some("div")
                && dom_help::class_list(n)
                    .iter()
                    .any(|c| c == "bookmark-title")
        })
        .map(|n| dom_help::text_content(&n))
        .unwrap_or_default();
        let description = strip_to_sentence(
            &find_first_match(bookmark, &|n| {
                dom_help::element_name(n).as_deref() == Some("div")
                    && dom_help::class_list(n)
                        .iter()
                        .any(|c| c == "bookmark-description")
            })
            .map(|n| dom_help::text_content(&n))
            .unwrap_or_default(),
        );
        // The trailing newline keeps the callout apart from what follows
        // when `singleLineBreaks` removes blank lines.
        let callout_block = escape_hashtags(&format!(
            "> [!info] {title}\n> {description}\n> [{link}]({link})\n"
        ));
        located.replace_with(vec![block_token(tokens, callout_block)]);
    }
}

/// The first sentence of a paragraph.
fn strip_to_sentence(paragraph: &str) -> String {
    let mut out = String::new();
    for c in paragraph.chars() {
        match c {
            '.' | '?' | '!' => {
                out.push(c);
                break;
            }
            '\n' => break,
            _ => out.push(c),
        }
    }
    out
}

/// Callout figures become blockquotes with an `[!important]` title line.
fn fix_notion_callouts(body: &Handle, tokens: &mut Vec<String>) {
    let callouts = dom_help::collect_located(body, &|n| {
        let classes = dom_help::class_list(n);
        dom_help::element_name(n).as_deref() == Some("figure")
            && classes.iter().any(|c| c == "callout")
    });
    // Innermost first: replacing an outer callout moves its content out of
    // the tree the inner ones were found in, and their text was lost.
    for located in callouts.into_iter().rev() {
        let callout = &located.node;
        // Can have 1-2 children; the last element child holds the content.
        let Some(content) = dom_help::element_children_of(callout).into_iter().last() else {
            continue;
        };
        let blockquote = dom_help::element("blockquote");
        for child in dom_help::take_children(&content) {
            dom_help::append_child(&blockquote, child);
        }
        quote_to_callout(&blockquote, tokens);
        located.replace_with(vec![blockquote]);
    }
}

/// Give the blockquote its callout title line. The `[!important] ` prefix
/// travels through a token so the markdown converter cannot escape it.
fn quote_to_callout(quote_block: &Handle, tokens: &mut Vec<String>) {
    let token = new_token(tokens, "[!important] ".to_string());
    let title_par = dom_help::element("p");
    dom_help::append_child(&title_par, dom_help::text_node(&token));

    let first = dom_help::children_of(quote_block).into_iter().next();
    let replace_first = match &first {
        None => {
            // An empty callout still becomes a callout.
            dom_help::append_child(quote_block, title_par.clone());
            let mut children = quote_block.children.borrow_mut();
            let par = children.pop().expect("just appended");
            children.insert(0, par);
            return;
        }
        Some(node) => match &node.data {
            NodeData::Text { contents } => {
                dom_help::append_child(&title_par, dom_help::text_node(&contents.borrow()));
                true
            }
            _ => {
                let name = dom_help::element_name(node).unwrap_or_default();
                if name == "p" {
                    // The title must fit one line: flatten `<br>`s to
                    // literal text.
                    for child in dom_help::take_children(node) {
                        if dom_help::element_name(&child).as_deref() == Some("br") {
                            dom_help::append_child(&title_par, dom_help::text_node("<br>"));
                        } else {
                            dom_help::append_child(&title_par, child);
                        }
                    }
                    true
                } else if matches!(name.as_str(), "em" | "strong" | "del" | "mark") {
                    dom_help::append_child(&title_par, flatten_brs(node));
                    dom_help::take_children(node);
                    true
                } else {
                    dom_help::append_child(quote_block, title_par.clone());
                    false
                }
            }
        },
    };
    if replace_first {
        let mut children = quote_block.children.borrow_mut();
        if children.is_empty() {
            children.push(title_par);
        } else {
            children[0] = title_par;
        }
    } else {
        let mut children = quote_block.children.borrow_mut();
        let par = children.pop().expect("just appended");
        children.insert(0, par);
    }
}

/// Deep clone with `<br>` nodes flattened to literal `<br>` text.
fn flatten_brs(node: &Handle) -> Handle {
    match &node.data {
        NodeData::Text { contents } => dom_help::text_node(&contents.borrow()),
        _ => {
            let copy = dom_help::element(&dom_help::element_name(node).unwrap_or_default());
            if let NodeData::Element { attrs, .. } = &node.data {
                for attr in attrs.borrow().iter() {
                    dom_help::set_attr(&copy, attr.name.local.as_ref(), &attr.value);
                }
            }
            for child in dom_help::children_of(node) {
                if dom_help::element_name(&child).as_deref() == Some("br") {
                    dom_help::append_child(&copy, dom_help::text_node("<br>"));
                } else {
                    dom_help::append_child(&copy, flatten_brs(&child));
                }
            }
            copy
        }
    }
}

/// Style tags go; equations become `$..$` / `$$..$$` via tokens.
fn fix_equations(body: &Handle, tokens: &mut Vec<String>) {
    for located in elements_of(body, "style") {
        located.remove();
    }
    // Notion adds an extra `<br>` if there is math just after a linebreak.
    strip_leading_br(body, "span", Some("notion-text-equation-token"));
    for located in dom_help::collect_located(body, &|n| {
        let classes = dom_help::class_list(n);
        dom_help::element_name(n).as_deref() == Some("figure")
            && classes.iter().any(|c| c == "equation")
    }) {
        let Some(annotation) = find_first_match(&located.node, &|n| {
            dom_help::element_name(n).as_deref() == Some("annotation")
        }) else {
            continue;
        };
        let math = format_math(&dom_help::text_content(&annotation), false);
        // The reference injects `$$..$$` text whose newlines later become
        // hard breaks.
        let math = format!("$${}$$", math.replace('\n', "  \n"));
        located.replace_with(vec![block_token(tokens, math)]);
    }
    for located in dom_help::collect_located(body, &|n| {
        let classes = dom_help::class_list(n);
        dom_help::element_name(n).as_deref() == Some("span")
            && classes.iter().any(|c| c == "notion-text-equation-token")
    }) {
        let Some(annotation) = find_first_match(&located.node, &|n| {
            dom_help::element_name(n).as_deref() == Some("annotation")
        }) else {
            continue;
        };
        let math = format_math(&dom_help::text_content(&annotation), true);
        let token = new_token(tokens, format!("${math}$"));
        located.replace_with(vec![dom_help::text_node(&token)]);
    }
}

/// Trim LaTeX whitespace artifacts, then join internal newlines (the
/// reference's `formatMath`; `\\` and `\ ` are its line-break/whitespace
/// escapes).
fn format_math(math: &str, inline: bool) -> String {
    let mut s = math;
    loop {
        if s.starts_with("\\\\") || s.starts_with("\\ ") {
            s = &s[2..];
        } else if let Some(rest) = s.strip_prefix(char::is_whitespace) {
            s = rest;
        } else {
            break;
        }
    }
    let keep = s
        .char_indices()
        .rev()
        .find(|(_, c)| !(c.is_whitespace() || *c == '\\'))
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(0);
    let trimmed = &s[..keep];
    if inline {
        collapse_newline_runs(trimmed, " ")
    } else {
        collapse_newline_runs(trimmed, "\n")
    }
}

fn collapse_newline_runs(text: &str, with: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_run = false;
    for c in text.chars() {
        if c == '\r' || c == '\n' {
            if !in_run {
                out.push_str(with);
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out
}

/// `<link>` elements carry no markdown meaning.
fn strip_link_formatting(body: &Handle) {
    for link in dom_help::find_all(body, &["link"]) {
        let text = dom_help::text_content(&link);
        dom_help::set_text_content(&link, &text);
    }
}

/// Text-node newlines become `<br>` (except inside code, where they are
/// restored as newlines).
fn encode_newlines_to_br(body: &Handle) {
    let text_nodes: Vec<Handle> = dom_help::collect_located(
        body,
        &|n| matches!(&n.data, NodeData::Text { contents } if contents.borrow().contains('\n')),
    )
    .into_iter()
    .map(|l| l.node)
    .collect();
    for node in text_nodes {
        let Some(located) = dom_help::collect_located(body, &|n| Rc::ptr_eq(n, &node))
            .into_iter()
            .next()
        else {
            continue;
        };
        let data = match &node.data {
            NodeData::Text { contents } => contents.borrow().clone(),
            _ => continue,
        };
        let parts: Vec<&str> = data.split('\n').collect();
        let mut replacement: Vec<Handle> = Vec::new();
        for (i, part) in parts.iter().enumerate() {
            if !part.is_empty() {
                replacement.push(dom_help::text_node(part));
            }
            if i < parts.len() - 1 {
                replacement.push(dom_help::element("br"));
            }
        }
        located.replace_with(replacement);
    }
    // Since `<br>` is ignored in codeblocks, put the newlines back.
    for code in dom_help::find_all(body, &["code"]) {
        for br in dom_help::find_all(&code, &["br"]) {
            if let Some(located) = dom_help::collect_located(&code, &|n| Rc::ptr_eq(n, &br))
                .into_iter()
                .next()
            {
                located.replace_with(vec![dom_help::text_node("\n")]);
            }
        }
    }
}

/// Notion date displays open with `@`; it is not part of the date.
fn fix_notion_dates(body: &Handle) {
    for time in dom_help::find_all(body, &["time"]) {
        let text = dom_help::text_content(&time).replace('@', "");
        dom_help::set_text_content(&time, &text);
    }
}

/// Toggle headings carry their heading level as a font size.
fn fix_toggle_headings(body: &Handle) {
    const SIZES: [(&str, &str); 3] = [("1.875em", "h1"), ("1.5em", "h2"), ("1.25em", "h3")];
    for located in elements_of(body, "summary") {
        let Some(style) = dom_help::get_attr(&located.node, "style") else {
            continue;
        };
        for (size, heading) in SIZES {
            if style.contains(size) {
                let el = dom_help::element(heading);
                // The nodes move, not their text: links and code stay. A
                // heading is one line.
                replace_line_breaks(&located.node, " ");
                for child in dom_help::take_children(&located.node) {
                    dom_help::append_child(&el, child);
                }
                located.replace_with(vec![el]);
                break;
            }
        }
    }
}

/// `display: contents` wrappers around single lists would break the
/// markdown list rendering; unwrap them.
fn unwrap_notion_list_wrappers(body: &Handle) {
    for located in dom_help::collect_located(body, &|n| {
        if dom_help::element_name(n).as_deref() != Some("div") {
            return false;
        }
        let style = dom_help::get_attr(n, "style").unwrap_or_default();
        style.contains("display:contents") || style.contains("display: contents")
    }) {
        if !located.is_attached() {
            continue;
        }
        let element_children = dom_help::element_children_of(&located.node);
        let is_single_list = element_children.len() == 1
            && matches!(
                dom_help::element_name(&element_children[0]).as_deref(),
                Some("ol") | Some("ul")
            );
        if is_single_list {
            dom_help::hoist_children(&located);
        }
    }
}

/// Notion writes one `<ul>`/`<ol>` per item; merge adjacent same-tag
/// same-class runs into one list.
fn fix_notion_lists(body: &Handle, tag_name: &str) {
    for first in elements_of(body, tag_name) {
        if !first.is_attached() {
            continue;
        }
        let siblings = first.parent.children.borrow().clone();
        let Some(start_idx) = siblings.iter().position(|c| Rc::ptr_eq(c, &first.node)) else {
            continue;
        };
        let first_class = dom_help::get_attr(&first.node, "class").unwrap_or_default();
        let mut end_idx = start_idx;
        for (scan, _item) in siblings.iter().enumerate().skip(start_idx + 1) {
            let sibling = &siblings[scan];
            if dom_help::element_name(sibling).as_deref() != Some(tag_name) {
                break;
            }
            if dom_help::get_attr(sibling, "class").unwrap_or_default() != first_class {
                break;
            }
            end_idx = scan;
        }
        if end_idx == start_idx {
            continue;
        }
        // Take (not clone) the items: the merged-away lists must not
        // retain them, or their Drop would drain the li's children.
        let mut items = dom_help::take_children(&first.node);
        for sibling in &siblings[start_idx + 1..=end_idx] {
            items.extend(dom_help::take_children(sibling));
        }
        let joined = dom_help::element(tag_name);
        if let Some(start) = dom_help::get_attr(&first.node, "start") {
            dom_help::set_attr(&joined, "start", &start);
        }
        for item in items {
            dom_help::append_child(&joined, item);
        }
        let mut parent_children = first.parent.children.borrow_mut();
        let current_start = parent_children
            .iter()
            .position(|c| Rc::ptr_eq(c, &first.node))
            .unwrap_or(start_idx);
        let end = current_start + (end_idx - start_idx);
        parent_children.splice(current_start..=end, std::iter::once(joined));
    }
}

/// Notion's code-block language class is capitalized (`Mermaid`); the
/// markdown fence expects lowercase.
fn fix_mermaid_codeblock(body: &Handle) {
    for located in dom_help::collect_located(body, &|n| {
        dom_help::class_list(n)
            .iter()
            .any(|c| c == "language-Mermaid")
    }) {
        let new_class: Vec<String> = dom_help::class_list(&located.node)
            .into_iter()
            .map(|c| {
                if c == "language-Mermaid" {
                    "language-mermaid".to_string()
                } else {
                    c
                }
            })
            .collect();
        dom_help::set_attr(&located.node, "class", &new_class.join(" "));
    }
}

/// Checkbox spans become task markers.
fn add_checkboxes(body: &Handle) {
    for (token_class, marker) in [("checkbox-on", "[x] "), ("checkbox-off", "[ ] ")] {
        let boxes = dom_help::collect_located(body, &|n| {
            let classes = dom_help::class_list(n);
            classes.iter().any(|c| c == "checkbox") && classes.iter().any(|c| c == token_class)
        });
        for located in boxes {
            located.replace_with(vec![dom_help::text_node(marker)]);
        }
    }
}

/// Rebuild the ToC nav as a nested list, indent classes to nesting.
fn format_table_of_contents(body: &Handle) {
    let toc_nav = find_first_match(body, &|n| {
        dom_help::class_list(n)
            .iter()
            .any(|c| c == "table_of_contents")
    });
    let Some(toc_nav) = toc_nav else { return };
    let items = dom_help::element_children_of(&toc_nav);
    if items.is_empty() {
        return;
    }

    let indent_of = |item: &Handle| -> i64 {
        // The indent level is the final character of the second class.
        dom_help::class_list(item)
            .get(1)
            .and_then(|c| c.chars().last())
            .and_then(|c| c.to_string().parse().ok())
            .unwrap_or(-1)
    };

    let toc_new = dom_help::element("ul");
    struct Level {
        indent: i64,
        list: Handle,
        last_item: Handle,
    }
    let new_item = |item: &Handle| -> (Handle, i64) {
        let li = dom_help::element("li");
        for child in dom_help::take_children(item) {
            dom_help::append_child(&li, child);
        }
        (li.clone(), indent_of(item))
    };

    let (li0, indent0) = new_item(&items[0]);
    dom_help::append_child(&toc_new, li0.clone());
    let mut stack: Vec<Level> = vec![Level {
        indent: indent0,
        list: toc_new.clone(),
        last_item: li0,
    }];

    for item in items.iter().skip(1) {
        let (li, indent) = new_item(item);
        while stack.len() > 1 && stack.last().unwrap().indent > indent {
            stack.pop();
        }
        let top = stack.last().unwrap();
        if indent > top.indent {
            // Nest under the previous item's new sublist.
            let sub_list = dom_help::element("ul");
            dom_help::append_child(&top.last_item, sub_list.clone());
            dom_help::append_child(&sub_list, li.clone());
            stack.push(Level {
                indent,
                list: sub_list,
                last_item: li,
            });
        } else {
            dom_help::append_child(&top.list, li.clone());
            stack.last_mut().unwrap().last_item = li;
        }
    }
    if let Some(located) = dom_help::collect_located(body, &|n| Rc::ptr_eq(n, &toc_nav))
        .into_iter()
        .next()
    {
        located.replace_with(vec![toc_new]);
    }
}

/// Notion's inline database chrome (user chips, checkbox glyphs, selected
/// value pills, invalid links) simplifies to plain text.
fn format_databases(body: &Handle) {
    for user in dom_help::find_all(body, &["span"]) {
        if dom_help::get_attr(&user, "class").as_deref() == Some("user") {
            let text = dom_help::text_content(&user);
            dom_help::set_text_content(&user, &text);
        }
    }

    for td in dom_help::find_all(body, &["td"]) {
        for checkbox in dom_help::find_all_where(&td, "div", &|classes| {
            classes.iter().any(|c| c.contains("checkbox"))
        }) {
            let span = dom_help::element("span");
            dom_help::set_text_content(
                &span,
                if dom_help::class_list(&checkbox)
                    .iter()
                    .any(|c| c == "checkbox-on")
                {
                    "X"
                } else {
                    ""
                },
            );
            if let Some(located) = dom_help::collect_located(&td, &|n| Rc::ptr_eq(n, &checkbox))
                .into_iter()
                .next()
            {
                located.replace_with(vec![span]);
            }
        }
    }

    // Selected-value pills gain a trailing comma except the last in their
    // cell.
    for located in dom_help::collect_located(body, &|n| {
        dom_help::element_name(n).as_deref() == Some("span")
            && dom_help::get_attr(n, "class")
                .unwrap_or_default()
                .contains("selected-value")
    }) {
        if !located.is_attached() {
            continue;
        }
        let last_element = dom_help::element_children_of(&located.parent)
            .into_iter()
            .last();
        if last_element.is_some_and(|e| Rc::ptr_eq(&e, &located.node)) {
            continue;
        }
        let text = format!("{}, ", dom_help::text_content(&located.node));
        dom_help::set_text_content(&located.node, &text);
    }

    // Strip URLs which aren't valid, changing them to normal text.
    for located in
        dom_help::collect_located(body, &|n| dom_help::element_name(n).as_deref() == Some("a"))
    {
        let href = dom_help::get_attr(&located.node, "href").unwrap_or_default();
        let valid =
            href.starts_with("https://") || href.starts_with("http://") || href.starts_with("www.");
        if !valid {
            let span = dom_help::element("span");
            dom_help::set_text_content(&span, &dom_help::text_content(&located.node));
            located.replace_with(vec![span]);
        }
    }
}

/// The reference pipeline's `htmlToMarkdown` leaves square brackets in
/// text unescaped (wikilinks, callout markers, task markers all reach the
/// markdown raw); the crate's converter escapes them like Turndown does.
/// Undo exactly those two escapes.
fn unescape_markdown_brackets(markdown: &str) -> String {
    markdown.replace("\\[", "[").replace("\\]", "]")
}

/// `singleLineBreaks`: any blank line not followed by a quote collapses.
fn collapse_blank_lines_outside_quotes(markdown: &str) -> String {
    let bytes = markdown.as_bytes();
    let mut out = String::with_capacity(markdown.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' && bytes.get(i + 1) == Some(&b'\n') && bytes.get(i + 2) != Some(&b'>')
        {
            out.push('\n');
            i += 2;
            continue;
        }
        // Copy one full UTF-8 sequence.
        let len = utf8_seq_len(bytes[i]);
        let end = (i + len).min(bytes.len());
        out.push_str(&markdown[i..end]);
        i = end;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::notion::info::{parse_file_info, NotionExportEntry};

    const ID: &str = "0123456789abcdef0123456789abcdef";

    fn info() -> NotionResolverInfo {
        NotionResolverInfo::new(String::new(), false)
    }

    fn convert(html: &str) -> String {
        convert_with(info(), html)
    }

    fn convert_with(info: NotionResolverInfo, html: &str) -> String {
        let mut warnings: Vec<String> = Vec::new();
        convert_html_to_markdown(&info, "", html, None, &mut |message, _key| {
            warnings.push(message.to_string())
        })
        .map_err(|e| format!("{e}"))
        .unwrap()
    }

    fn page(rows: &str, body: &str, lang: &str) -> String {
        format!(
            "<html{lang}><head><title>Page</title></head><body><article id=\"{ID}\"><table class=\"properties\"><tbody>{rows}</tbody></table><div class=\"page-body\">{body}</div></article></body></html>"
        )
    }

    fn row(kind: &str, title: &str, value: &str) -> String {
        format!(
            "<tr class=\"property-row property-row-{kind} extra-class\"><th>{title}</th><td>{value}</td></tr>"
        )
    }

    // -- properties ---------------------------------------------------------

    #[test]
    fn properties_become_frontmatter_like_the_recording() {
        let html = "<html><head><title>Espresso machine</title></head><body><article id=\"1590080a-a5a3-8024-88c2-e857dea7aa7e\" class=\"page sans\"><header><h1 class=\"page-title\">Espresso machine</h1><p class=\"page-description\"></p><table class=\"properties\"><tbody><tr class=\"property-row property-row-text\"><th><span class=\"icon property-icon\"></span>Notes</th><td>Double boiler, plumbed in.</td></tr><tr class=\"property-row property-row-number\"><th><span class=\"icon property-icon\"></span>Price</th><td>67.3</td></tr><tr class=\"property-row property-row-number\"><th><span class=\"icon property-icon\"></span>Price (BRL)</th><td>R$67.3</td></tr><tr class=\"property-row property-row-number\"><th><span class=\"icon property-icon\"></span>Price (USD)</th><td>$1,234.56</td></tr><tr class=\"property-row property-row-number\"><th><span class=\"icon property-icon\"></span>Discount</th><td>15%</td></tr><tr class=\"property-row property-row-auto_increment_id\"><th><span class=\"icon property-icon\"></span>ID</th><td>12</td></tr><tr class=\"property-row property-row-select\"><th><span class=\"icon property-icon\"></span>Status</th><td><span class=\"selected-value select-value-color-blue\">Owned</span></td></tr><tr class=\"property-row property-row-multi_select\"><th><span class=\"icon property-icon\"></span>Tags</th><td><span class=\"selected-value select-value-color-green\">home office</span><span class=\"selected-value select-value-color-orange\">coffee</span></td></tr><tr class=\"property-row property-row-checkbox\"><th><span class=\"icon property-icon\"></span>Serviced</th><td><div class=\"checkbox checkbox-on\"></div></td></tr><tr class=\"property-row property-row-checkbox\"><th><span class=\"icon property-icon\"></span>Sold</th><td><div class=\"checkbox checkbox-off\"></div></td></tr><tr class=\"property-row property-row-date\"><th><span class=\"icon property-icon\"></span>Bought</th><td><time>@March 1, 2024</time></td></tr><tr class=\"property-row property-row-url\"><th><span class=\"icon property-icon\"></span>Manual</th><td><a href=\"https://example.com/manual\">https://example.com/manual</a></td></tr><tr class=\"property-row property-row-text\"><th><span class=\"icon property-icon\"></span>Empty</th><td></td></tr></tbody></table></header><div class=\"page-body\"><p id=\"15c0080a-a5a3-80b1-8bf8-d77dc412b120\" class=\"\">A row kept for its properties rather than its body.</p></div></article></body>"
            .to_string();
        let markdown = convert(&html);
        let expected = "---\nNotes: Double boiler, plumbed in.\nPrice: 67.3\nPrice (BRL): R$67.3\nPrice (USD): $1,234.56\nDiscount: 15%\nID: 12\nStatus: Owned\ntags:\n  - home-office\n  - coffee\nServiced: true\nSold: false\nBought: 2024-03-01\nManual: https://example.com/manual\n---\nA row kept for its properties rather than its body.";
        assert_eq!(markdown, expected);
    }

    #[test]
    fn place_properties_keep_the_address() {
        let html = page(
            &format!(
                "{}{}",
                row("place", "Place", "123 Rue de Paris, Lyon"),
                row("checkbox", "Done", "<div class=\"checkbox-on\"></div>")
            ),
            "<p>Keep the page body.</p>",
            "",
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("Place: 123 Rue de Paris, Lyon"),
            "{markdown}"
        );
        assert!(markdown.contains("Done: true"), "{markdown}");
        assert!(markdown.contains("Keep the page body."), "{markdown}");
    }

    #[test]
    fn unknown_property_types_preserve_text_with_a_warning() {
        let html = page(
            &row("new_type", "Future property", "<span>A value</span>"),
            "<p>Keep the page body.</p>",
            "",
        );
        let mut warnings: Vec<String> = Vec::new();
        let markdown = convert_html_to_markdown(&info(), "", &html, None, &mut |m, _k| {
            warnings.push(m.to_string())
        })
        .unwrap();
        assert!(markdown.contains("Future property: A value"), "{markdown}");
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("Future property"));
        assert!(warnings[0].contains("new_type"));
        assert!(warnings[0].contains("text"));
    }

    #[test]
    fn machine_readable_dates_win_over_display_text() {
        let html = page(
            &row(
                "date",
                "Date",
                "<time datetime=\"2026-10-12T10:34:00+02:00\">@12/10/2026</time>",
            ),
            "<p>b</p>",
            "",
        );
        let markdown = convert(&html);
        assert!(markdown.contains("Date: 2026-10-12T10:34"), "{markdown}");
    }

    #[test]
    fn unreadable_dates_keep_their_value() {
        let html = page(
            &row("date", "Invalid", "<time>@31 février 2026</time>"),
            "<p>b</p>",
            "",
        );
        let mut warnings: Vec<String> = Vec::new();
        let markdown = convert_html_to_markdown(&info(), "", &html, None, &mut |m, _k| {
            warnings.push(m.to_string())
        })
        .unwrap();
        assert!(markdown.contains("Invalid: 31 février 2026"), "{markdown}");
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("Kept its value as text")),
            "{warnings:?}"
        );
    }

    #[test]
    fn ambiguous_numeric_dates_stay_text_without_evidence() {
        let html = page(
            &row("date", "Date", "<time>@12/10/2026</time>"),
            "<p>b</p>",
            "",
        );
        let markdown = convert(&html);
        assert!(markdown.contains("Date: 12/10/2026"), "{markdown}");
    }

    #[test]
    fn language_evidence_resolves_numeric_dates() {
        // lang=fr supplies day-first evidence during observe.
        let html = page(
            &row("date", "Date", "<time>@12/10/2026</time>"),
            "<p>b</p>",
            " lang=\"fr\"",
        );
        assert!(convert(&html).contains("Date: 2026-10-12"));

        let html = page(
            &row("date", "Date", "<time>@12/10/2026</time>"),
            "<p>b</p>",
            " lang=\"en-US\"",
        );
        assert!(convert(&html).contains("Date: 2026-12-10"));
    }

    #[test]
    fn created_and_edited_times_format() {
        let html = page(
            &format!(
                "{}{}",
                row(
                    "created_time",
                    "Created",
                    "<time>@11 janvier 2026 09:05</time>"
                ),
                row(
                    "last_edited_time",
                    "Edited",
                    "<time>@18/09/2026 10:34</time>"
                )
            ),
            "<p>b</p>",
            "",
        );
        let markdown = convert(&html);
        assert!(markdown.contains("Created: 2026-01-11T09:05"), "{markdown}");
        // 18/09 is unambiguous day-first (18 > 12).
        assert!(markdown.contains("Edited: 2026-09-18T10:34"), "{markdown}");
    }

    #[test]
    fn date_ranges_join_with_a_dash() {
        let html = page(
            &row(
                "date",
                "Range",
                "<time>@11 janvier 2026</time> → <time>@19 septembre 2026 10:34</time>",
            ),
            "<p>b</p>",
            "",
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("Range: 2026-01-11 - 2026-09-19T10:34"),
            "{markdown}"
        );
    }

    // -- body conversion ----------------------------------------------------

    #[test]
    fn page_body_required() {
        let err = convert_html_to_markdown(
            &info(),
            "",
            "<html><body><article id=\"x\"></article></body></html>",
            None,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(err.is_no_page_body());
    }

    #[test]
    fn relations_become_wikilinks() {
        let mut resolver = info();
        let target_id = "1123456789abcdef0123456789abcdef";
        let name = format!("Target {target_id}");
        parse_file_info(
            &mut resolver,
            &NotionExportEntry {
                filepath: format!("{name}.html"),
                name: format!("{name}.html"),
                extension: "html".to_string(),
                year: None,
                text: Some(format!(
                    "<html><head><title>Target</title></head><body><article id=\"{target_id}\"><div class=\"page-body\"></div></article></body></html>"
                )),
            },
        )
        .unwrap();
        let html = format!(
            "<html><head><title>Page</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><p>See <a href=\"Target%20{target_id}.html\">Target</a>.</p></div></article></body></html>"
        );
        let markdown = convert_with(resolver, &html);
        assert!(markdown.contains("See [[Target]]."), "{markdown}");
    }

    #[test]
    fn attachments_embed_and_link() {
        let mut resolver = info();
        let name = "felis-catus.jpg";
        parse_file_info(
            &mut resolver,
            &NotionExportEntry {
                filepath: format!("Export/Page {ID}/{name}"),
                name: name.to_string(),
                extension: "jpg".to_string(),
                year: None,
                text: None,
            },
        )
        .unwrap();
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><figure><div class=\"source\"><a href=\"felis-catus.jpg\">felis-catus.jpg</a></div></figure></div></article></body></html>"
        );
        // Attachment links resolve when the href is contained in a
        // recorded attachment path.
        let markdown = convert_with(resolver, &html);
        assert!(markdown.contains("![[felis-catus.jpg]]"), "{markdown}");
    }

    #[test]
    fn callouts_become_important_quotes() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><figure class=\"callout\"><div class=\"callout-icon\">icon</div><div class=\"callout-content\"><p>This is a callout…</p><div class=\"indented\"><p>with a nested text block.</p></div></div></figure></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("> [!important] This is a callout…"),
            "{markdown}"
        );
        assert!(
            markdown.contains("> with a nested text block."),
            "{markdown}"
        );
    }

    #[test]
    fn bookmarks_become_info_callouts() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><a class=\"bookmark source\" href=\"https://w.wiki/Wz6\"><div class=\"bookmark-title\">Cat</div><div class=\"bookmark-description\">The cat, also referred to as the domestic cat, is a small carnivorous mammal. It is the only domesticated species.</div></a></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("> [!info] Cat"), "{markdown}");
        assert!(
            markdown.contains(
                "> The cat, also referred to as the domestic cat, is a small carnivorous mammal."
            ),
            "{markdown}"
        );
        assert!(markdown.contains("> https://w.wiki/Wz6"), "{markdown}");
    }

    #[test]
    fn equations_survive() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><figure class=\"equation\"><div class=\"annotation\"><annotation encoding=\"application/x-tex\">f(\\theta)=e^{{i\\theta}}</annotation></div></figure><p><span class=\"notion-text-equation-token\"><annotation encoding=\"application/x-tex\">a+b</annotation></span></p></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("$$f(\\theta)=e^{i\\theta}$$"),
            "{markdown}"
        );
        assert!(markdown.contains("$a+b$"), "{markdown}");
    }

    #[test]
    fn checkboxes_become_tasks() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><ul class=\"to-do-list\"><li><div class=\"checkbox checkbox-on\"></div>done thing</li><li><div class=\"checkbox checkbox-off\"></div>open thing</li></ul></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("[x] done thing") || markdown.contains("[x]  done thing"),
            "{markdown}"
        );
        assert!(
            markdown.contains("[ ] open thing") || markdown.contains("[ ]  open thing"),
            "{markdown}"
        );
    }

    #[test]
    fn toggle_headings_map_by_font_size() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><details><summary style=\"font-size:1.875em\">A Toggle Heading 1</summary><div>hidden text</div></details></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("# A Toggle Heading 1"), "{markdown}");
        assert!(markdown.contains("hidden text"), "{markdown}");
    }

    #[test]
    fn mermaid_codeblocks_lowercase() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><pre><code class=\"language-Mermaid\">graph TD</code></pre></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("```mermaid"), "{markdown}");
    }

    #[test]
    fn table_of_contents_becomes_nested_list() {
        // ToC anchors point at heading block ids (32-char runs).
        let id2 = "2".repeat(32);
        let id3 = "3".repeat(32);
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><nav class=\"table_of_contents\"><div class=\"table_of_contents-item table_of_contents-indent-1\"><a href=\"#{ID}\">One</a></div><div class=\"table_of_contents-item table_of_contents-indent-2\"><a href=\"#{id2}\">Two</a></div><div class=\"table_of_contents-item table_of_contents-indent-1\"><a href=\"#{id3}\">Three</a></div></nav></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("- [[#One]]"), "{markdown}");
        // The deeper item nests one level in.
        assert!(markdown.contains("  - [[#Two]]"), "{markdown}");
        assert!(markdown.contains("- [[#Three]]"), "{markdown}");
    }

    #[test]
    fn description_prepends() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><p class=\"page-description\">Above the fold.</p><div class=\"page-body\"><p>Body.</p></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(
            markdown.starts_with("Above the fold.\n\nBody."),
            "{markdown}"
        );
    }

    #[test]
    fn single_line_breaks_option_collapses() {
        let mut resolver = NotionResolverInfo::new(String::new(), true);
        resolver.single_line_breaks = true;
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><p>One.</p><p>Two.</p><blockquote><p>Quote.</p></blockquote><p>Three.</p></div></article></body></html>"
        );
        let markdown = convert_with(resolver, &html);
        // Blank lines before blockquotes survive; other paragraph joins
        // collapse to single newlines.
        assert!(!markdown.contains("One.\n\nTwo."), "{markdown}");
        assert!(
            markdown.contains("\n> Quote.") || markdown.contains("\n\n> Quote."),
            "{markdown}"
        );
    }

    #[test]
    fn adjacent_lists_merge() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><ul class=\"bulleted-list\"><li>one</li></ul><ul class=\"bulleted-list\"><li>two</li></ul></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("- one\n- two"), "{markdown}");
    }

    #[test]
    fn notion_dates_strip_at_marks() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><p>On <time>@March 1, 2024</time> it happened.</p></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(
            markdown.contains("On March 1, 2024 it happened."),
            "{markdown}"
        );
    }

    #[test]
    fn hashtags_in_body_are_escaped() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><p>mention #support here</p></div></article></body></html>"
        );
        let markdown = convert(&html);
        assert!(markdown.contains("\\#support"), "{markdown}");
    }

    #[test]
    fn database_tables_convert_with_text_checkboxes() {
        let html = format!(
            "<html><head><title>P</title></head><body><article id=\"{ID}\"><div class=\"page-body\"><table class=\"simple-table\"><tbody><tr><td><div class=\"checkbox checkbox-on\"></div></td><td><span class=\"user\">Ada</span></td></tr></tbody></table></div></article></body></html>"
        );
        let markdown = convert(&html);
        // The task-marker pass reaches table checkboxes first, exactly
        // like the reference's ordering.
        assert!(markdown.contains("[x]"), "{markdown}");
        assert!(markdown.contains("Ada"), "{markdown}");
    }
}

#[cfg(test)]
#[path = "convert_regression_tests.rs"]
mod regression_tests;
