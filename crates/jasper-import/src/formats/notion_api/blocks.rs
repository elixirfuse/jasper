//! Notion block → markdown conversion (port of the reference
//! `block-converter.ts`).
//!
//! Child pages import recursively and render as wiki links; child
//! databases become `[[DATABASE_PLACEHOLDER:id]]` placeholders that the
//! caller resolves after conversion (the rows may take a while to import,
//! and the note text is finished once they are all in). Attachments
//! download through the injected transport.

use serde_json::Value as Json;
use std::cell::RefCell;
use std::collections::HashMap;

use crate::context::ImportContext;
use crate::formats::base::ImporterBase;
use crate::vault::VaultWriter;

use super::attachment::{self, AttachmentSite};
use super::client::NotionClient;
use super::model;
use super::richtext::{self, MentionSink};
use super::synced;
use super::Run;

/// Deepest nesting of block lists (child blocks and synced blocks) within
/// one page. Each child page starts its own count (see
/// `fetch_and_import_page`).
pub(crate) const MAX_BLOCK_DEPTH: usize = 64;

/// Deepest nesting of block lists across a whole page tree (child pages
/// recurse through `convert_blocks`). Only a stack bound against a hostile
/// server: fresh child-page ids never hit `processed_pages`, and each page
/// may nest up to `MAX_BLOCK_DEPTH`. Real trees sit far below it.
pub(crate) const MAX_TOTAL_BLOCK_DEPTH: usize = 128;

/// Everything one block-conversion pass needs. Cheap to clone per
/// recursion; caches live in [`Run`].
#[derive(Clone)]
pub(crate) struct ConvCtx<'a> {
    pub run: &'a Run,
    pub client: &'a NotionClient<'a>,
    pub ctx: &'a ImportContext,
    pub vault: &'a dyn VaultWriter,
    pub base: &'a ImporterBase,
    /// Folder the current note lives in (attachment and child-page home).
    pub folder: String,
    /// The current note's own path (with extension), for error messages.
    pub file: String,
    /// Title of the page being imported (attachment naming fallback).
    pub page_title: String,
    pub download_external: bool,
    pub single_line_breaks: bool,
    pub indent: usize,
    /// This page is only being walked to reach its children; markdown is
    /// thrown away, so nothing it points at is worth fetching.
    pub for_children_only: bool,
    /// Converting synced-block content (child pages/databases defer).
    pub in_synced_block: bool,
    /// Mentioned pages/databases collected for the current page.
    pub mentions: &'a RefCell<Mentions>,
}

impl<'a> ConvCtx<'a> {
    pub fn with_indent(&self, indent: usize) -> Self {
        let mut copy = self.clone();
        copy.indent = indent;
        copy
    }
}

/// Mentioned page/database ids, each with the text to show when its target
/// is not imported.
pub(crate) type Mentions = HashMap<String, String>;

impl MentionSink for RefCell<Mentions> {
    fn record_mention(&self, id: &str, fallback: &str) {
        self.borrow_mut()
            .insert(id.to_string(), fallback.to_string());
    }
}

fn is_list_type(block_type: &str) -> bool {
    matches!(
        block_type,
        "bulleted_list_item" | "numbered_list_item" | "to_do"
    )
}

fn is_heading(block: &Json) -> bool {
    matches!(
        model::block_type(block),
        Some("heading_1") | Some("heading_2") | Some("heading_3") | Some("heading_4")
    )
}

fn is_empty_paragraph(block: &Json) -> bool {
    match model::payload(block, "paragraph") {
        Some(payload) => {
            model::payload_rich_text(payload).is_empty() && !model::has_children(block)
        }
        None => false,
    }
}

/// Whether an empty line belongs between two blocks, balancing Notion's
/// own structure against what markdown syntax requires.
fn should_add_spacing(current: &str, next: &str, cc: &ConvCtx) -> bool {
    let single = cc.single_line_breaks;
    let (current_is_list, next_is_list) = (is_list_type(current), is_list_type(next));

    if cc.indent > 0 {
        if matches!(current, "callout" | "toggle" | "quote" | "table") {
            return true;
        }
        if next == "table" {
            return true;
        }
        return false;
    }

    if single {
        if matches!(current, "callout" | "toggle" | "quote") {
            return true;
        }
        if current_is_list && !next_is_list {
            return true;
        }
        if current == "table" || next == "table" {
            return true;
        }
        if next == "divider" {
            return true;
        }
        return false;
    }

    // Default: space between blocks, except compact consecutive list items.
    !(current_is_list && next_is_list)
}

/// Convert a list of blocks to markdown, honoring cancellation between
/// blocks and splicing toggleable-heading children in as siblings.
pub(crate) fn convert_blocks(
    blocks: &[Json],
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> String {
    // Every recursion (child blocks, synced blocks, child pages) passes
    // through here; an untrusted server can nest without end.
    let depth = &cc.run.block_depth;
    let total = &cc.run.total_block_depth;
    let reason = if depth.get() >= MAX_BLOCK_DEPTH {
        Some(format!(
            "content nested more than {MAX_BLOCK_DEPTH} levels deep; deeper blocks skipped"
        ))
    } else if total.get() >= MAX_TOTAL_BLOCK_DEPTH {
        Some(format!(
            "pages and content nested more than {MAX_TOTAL_BLOCK_DEPTH} levels deep; deeper blocks skipped"
        ))
    } else {
        None
    };
    if reason.is_some() {
        cc.ctx.report_failed(cc.file.clone(), reason);
        return String::new();
    }
    depth.set(depth.get() + 1);
    total.set(total.get() + 1);
    let markdown = convert_block_list(blocks, cc, counters);
    total.set(total.get() - 1);
    depth.set(depth.get() - 1);
    markdown
}

fn convert_block_list(
    blocks: &[Json],
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> String {
    // Every list numbers from 1. The caller's list may be at this indent
    // too (quotes, callouts, and toggles restart at 0), so its count is set
    // aside and put back.
    let outer_count = counters.remove(&cc.indent);
    let mut list: Vec<Json> = blocks.to_vec();
    let mut lines: Vec<String> = Vec::new();
    let mut index = 0;
    while index < list.len() {
        if cc.ctx.should_stop() {
            break;
        }
        let block = list[index].clone();

        // A toggleable heading's children continue the document as its
        // siblings (the destination folds whatever follows a heading).
        if is_heading(&block) && model::has_children(&block) {
            if let Some(children) = fetch_children(&block, cc, "toggleable heading") {
                let mut pos = index + 1;
                #[allow(clippy::explicit_counter_loop)] // pos continues across loop iterations
                for child in children {
                    list.insert(pos, child);
                    pos += 1;
                }
            }
        }

        let block_type = model::block_type(&block).unwrap_or("");
        // Any other block ends a numbered list; the next one starts over.
        if block_type != "numbered_list_item" {
            counters.remove(&cc.indent);
        }

        let markdown = convert_block(&block, cc, counters);

        if markdown.is_empty() && block_type == "paragraph" {
            // Notion's explicit empty line is worth preserving.
            lines.push(String::new());
        } else if !markdown.is_empty() {
            lines.push(markdown);
            if index + 1 < list.len() {
                let next = &list[index + 1];
                let next_is_empty = !cc.single_line_breaks && is_empty_paragraph(next);
                let next_type = model::block_type(next).unwrap_or("");
                if should_add_spacing(block_type, next_type, cc) && !next_is_empty {
                    lines.push(String::new());
                }
            }
        }
        index += 1;
    }
    match outer_count {
        Some(count) => counters.insert(cc.indent, count),
        None => counters.remove(&cc.indent),
    };
    lines.join("\n")
}

/// Fetch and convert children at `indent` (or the current indent), with
/// the reference's error handling: report and continue.
fn children_markdown(
    block: &Json,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
    indent: Option<usize>,
    error_label: &str,
) -> Option<String> {
    if !model::has_children(block) {
        return None;
    }
    let children = fetch_children(block, cc, error_label)?;
    let child_cc = match indent {
        Some(n) => cc.with_indent(n),
        None => cc.clone(),
    };
    Some(convert_blocks(&children, &child_cc, counters))
}

/// Cached children of a block; `None` when empty or failed (reported).
fn fetch_children(block: &Json, cc: &ConvCtx, error_label: &str) -> Option<Vec<Json>> {
    let id = model::block_id(block);
    // Each block's children convert once per run (see `Run::expanded_blocks`);
    // this also ends a toggle heading that splices itself in forever.
    if !cc
        .run
        .expanded_blocks
        .borrow_mut()
        .insert(model::bare_id(&id))
    {
        return None;
    }
    match cc.run.block_children(cc.client, cc.ctx, &id) {
        Ok(children) if !children.is_empty() => Some(children),
        Ok(_) => None,
        Err(error) => {
            if error.is_cancelled() {
                return None;
            }
            cc.ctx.report_failed(
                format!("Failed to fetch children of {error_label} {id}"),
                Some(error.to_string()),
            );
            None
        }
    }
}

/// Prefix every line of a child block's markdown for callouts/quotes.
fn quote_indent(markdown: &str) -> String {
    markdown
        .split('\n')
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Convert one block by its type.
fn convert_block(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let block_type = model::block_type(block).unwrap_or("");
    match block_type {
        "paragraph" => convert_paragraph(block, cc, counters),
        "heading_1" | "heading_2" | "heading_3" | "heading_4" => convert_heading(block, cc),
        "bulleted_list_item" => convert_list_item(block, cc, counters, "- ", "bulleted_list_item"),
        "to_do" => convert_to_do(block, cc, counters),
        "numbered_list_item" => convert_numbered_list_item(block, cc, counters),
        "quote" => convert_quote(block, cc, counters),
        "callout" => convert_callout(block, cc, counters),
        "toggle" => convert_toggle(block, cc, counters),
        "divider" => "---".to_string(),
        "equation" => convert_equation(block),
        "code" => convert_code(block),
        "table" => convert_table(block, cc),
        "column_list" => convert_column_list(block, cc, counters),
        "bookmark" => convert_bookmark(block),
        "embed" => convert_embed(block),
        "link_preview" => convert_link_preview(block),
        "image" | "video" | "file" | "pdf" => convert_attachment_block(block, cc, block_type),
        "child_page" => convert_child_page(block, cc),
        "child_database" => convert_child_database(block, cc),
        "synced_block" => synced::convert_synced_block(block, cc, counters),
        "transcription" | "meeting_notes" => synced::convert_meeting_notes(block, cc, counters),
        "link_to_page" => convert_link_to_page(block, cc),
        // Generated from the page itself, so nothing is lost.
        "table_of_contents" | "breadcrumb" => String::new(),
        _ => skip_unknown_block(block_type, cc),
    }
}

/// Leave a block out of the note, reported once per type and note.
fn skip_unknown_block(block_type: &str, cc: &ConvCtx) -> String {
    if cc.run.first_unknown_block(&cc.file, block_type) {
        cc.ctx.report_skipped(
            format!("Block type {block_type} in {}", cc.file),
            Some("not supported by the importer".to_string()),
        );
    }
    String::new()
}

/// A "Link to page" block is a mention on its own line. It carries only an
/// id, so its fallback is the page's address in Notion.
fn convert_link_to_page(block: &Json, cc: &ConvCtx) -> String {
    let payload = model::object_of(block, "link_to_page");
    let target = model::string_of(payload, "type");
    let kind = match target.as_str() {
        "page_id" => "NOTION_PAGE",
        "database_id" => "NOTION_DB",
        // A link to a comment, which is not imported.
        _ => return skip_unknown_block("link_to_page", cc),
    };
    let id = model::string_of(payload, &target);
    if !super::is_safe_notion_id(&id) {
        return skip_unknown_block("link_to_page", cc);
    }
    let address = format!("https://www.notion.so/{}", model::bare_id(&id));
    // A mention of the same page knows its title, so that one is kept.
    cc.mentions
        .borrow_mut()
        .entry(id.clone())
        .or_insert_with(|| format!("[Notion page]({address})"));
    format!(
        "{}{}",
        four_spaces(cc.indent),
        richtext::placeholder(kind, &id)
    )
}

fn convert_paragraph(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let Some(payload) = model::payload(block, "paragraph") else {
        return String::new();
    };
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    if text.is_empty() && !model::has_children(block) {
        return String::new();
    }
    let indent = four_spaces(cc.indent);
    let mut markdown = if text.is_empty() {
        String::new()
    } else {
        format!("{indent}{text}")
    };
    if let Some(children) = children_markdown(block, cc, counters, Some(cc.indent + 1), "paragraph")
    {
        if !markdown.is_empty() {
            markdown.push('\n');
        }
        markdown.push_str(&children);
    }
    markdown
}

fn convert_heading(block: &Json, cc: &ConvCtx) -> String {
    let (prefix, key) = match model::block_type(block) {
        Some("heading_1") => ("# ", "heading_1"),
        Some("heading_2") => ("## ", "heading_2"),
        Some("heading_3") => ("### ", "heading_3"),
        Some("heading_4") => ("#### ", "heading_4"),
        _ => return String::new(),
    };
    let payload = model::object_of(block, key);
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    // A heading is one line; the rest of its text would drop out of it.
    let text = text.replace('\n', " ");
    format!("{}{prefix}{text}", four_spaces(cc.indent))
}

fn four_spaces(level: usize) -> String {
    "    ".repeat(level)
}

fn convert_list_item(
    block: &Json,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
    marker: &str,
    key: &str,
) -> String {
    let Some(payload) = model::payload(block, key) else {
        return String::new();
    };
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    let mut markdown = format!("{}{marker}{text}", four_spaces(cc.indent));
    if let Some(children) = children_markdown(block, cc, counters, Some(cc.indent + 1), key) {
        markdown.push('\n');
        markdown.push_str(&children);
    }
    markdown
}

fn convert_to_do(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let Some(payload) = model::payload(block, "to_do") else {
        return String::new();
    };
    let checkbox = if payload
        .get("checked")
        .and_then(Json::as_bool)
        .unwrap_or(false)
    {
        "[x]"
    } else {
        "[ ]"
    };
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    let mut markdown = format!("{}- {checkbox} {text}", four_spaces(cc.indent));
    if let Some(children) = children_markdown(block, cc, counters, Some(cc.indent + 1), "to_do") {
        markdown.push('\n');
        markdown.push_str(&children);
    }
    markdown
}

fn convert_numbered_list_item(
    block: &Json,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> String {
    let Some(payload) = model::payload(block, "numbered_list_item") else {
        return String::new();
    };
    let number = counters.entry(cc.indent).or_insert(0);
    *number += 1;
    let current = *number;
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    let mut markdown = format!("{}{current}. {text}", four_spaces(cc.indent));
    if let Some(children) = children_markdown(
        block,
        cc,
        counters,
        Some(cc.indent + 1),
        "numbered_list_item",
    ) {
        markdown.push('\n');
        markdown.push_str(&children);
    }
    markdown
}

fn convert_quote(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let Some(payload) = model::payload(block, "quote") else {
        return String::new();
    };
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    let mut markdown = quote_indent(&text);
    if let Some(children) = children_markdown(block, cc, counters, Some(0), "quote") {
        markdown.push('\n');
        markdown.push_str(&quote_indent(&children));
    }
    markdown
}

/// Map a callout icon to a callout kind the vault renders.
fn callout_kind(icon: &str) -> &'static str {
    match icon {
        "💡" | "⚡" => "tip",
        "⚠️" | "❗" => "warning",
        "❌" | "🚫" => "danger",
        "✅" | "✔️" => "success",
        "ℹ️" | "ℹ" => "info",
        "❓" | "🤔" => "question",
        _ => "note",
    }
}

fn convert_callout(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let Some(payload) = model::payload(block, "callout") else {
        return String::new();
    };
    let icon = model::object_of(payload, "icon");
    let emoji = icon
        .get("emoji")
        .and_then(Json::as_str)
        .filter(|e| !e.is_empty())
        .unwrap_or("📌");
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    let kind = callout_kind(emoji);
    let mut markdown = format!("> [!{kind}] {emoji}\n{}", quote_indent(&text));
    if let Some(children) = children_markdown(block, cc, counters, Some(0), "callout") {
        markdown.push('\n');
        markdown.push_str(&quote_indent(&children));
    }
    markdown
}

fn convert_toggle(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    let Some(payload) = model::payload(block, "toggle") else {
        return String::new();
    };
    let text = richtext::convert_rich_text(model::payload_rich_text(payload), Some(cc.mentions));
    // A foldable callout keeps the children reachable while collapsed.
    let mut markdown = quote_indent(&format!("[!note]+ {text}")) + "\n";
    if let Some(children) = children_markdown(block, cc, counters, Some(0), "toggle") {
        markdown.push_str(&quote_indent(&children));
    }
    markdown
}

fn convert_equation(block: &Json) -> String {
    let payload = model::object_of(block, "equation");
    let expression = model::string_of(payload, "expression");
    if expression.is_empty() {
        return String::new();
    }
    format!("$$\n{expression}\n$$")
}

fn convert_code(block: &Json) -> String {
    let Some(payload) = model::payload(block, "code") else {
        return String::new();
    };
    // Plain text only: formatting has no meaning inside a code fence.
    let code: String = model::payload_rich_text(payload)
        .iter()
        .filter_map(|t| t.get("plain_text").and_then(Json::as_str))
        .collect();
    let language = model::string_of(payload, "language");
    // Longer than any run in the code, or the block would end inside it.
    let fence = "`".repeat(richtext::longest_backtick_run(&code).max(2) + 1);
    format!("{fence}{language}\n{code}\n{fence}")
}

/// Escape each `|` that would end a table cell; one already escaped stays.
pub(crate) fn escape_pipes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut escaped = false;
    for ch in text.chars() {
        if ch == '|' && !escaped {
            out.push('\\');
        }
        escaped = ch == '\\' && !escaped;
        out.push(ch);
    }
    out
}

fn convert_table(block: &Json, cc: &ConvCtx) -> String {
    if model::payload(block, "table").is_none() {
        return String::new();
    }
    let id = model::block_id(block);
    let rows = match cc.run.block_children(cc.client, cc.ctx, &id) {
        Ok(rows) => rows,
        Err(error) => {
            if !error.is_cancelled() {
                cc.ctx.report_failed(
                    format!("Failed to fetch children of table {id}"),
                    Some(error.to_string()),
                );
            }
            return String::new();
        }
    };

    let mut out: Vec<String> = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let Some(payload) = model::payload(row, "table_row") else {
            continue;
        };
        let cells = model::array_of(payload, "cells");
        let rendered: Vec<String> = cells
            .iter()
            .map(|cell| {
                let mut content =
                    richtext::convert_rich_text(model::entries(cell), Some(cc.mentions));
                content = escape_pipes(&content.replace('\n', "<br>"));
                if content.trim().is_empty() {
                    content = " ".to_string();
                }
                content
            })
            .collect();
        out.push(format!("| {} |", rendered.join(" | ")));
        if row_index == 0 {
            let separators: Vec<&str> = rendered.iter().map(|_| "---").collect();
            out.push(format!("| {} |", separators.join(" | ")));
        }
    }
    out.join("\n")
}

fn convert_column_list(block: &Json, cc: &ConvCtx, counters: &mut HashMap<usize, usize>) -> String {
    if model::payload(block, "column_list").is_none() {
        return String::new();
    }
    // Columns flatten left to right; each is marked for clarity.
    let id = model::block_id(block);
    let columns = match cc.run.block_children(cc.client, cc.ctx, &id) {
        Ok(columns) => columns,
        Err(error) => {
            if !error.is_cancelled() {
                cc.ctx.report_failed(
                    format!("Failed to fetch children of column_list {id}"),
                    Some(error.to_string()),
                );
            }
            return String::new();
        }
    };
    let mut result = String::new();
    for (i, column) in columns.iter().enumerate() {
        if model::payload(column, "column").is_none() {
            continue;
        }
        result.push_str(&format!("<!-- Column {} -->\n", i + 1));
        if let Some(children) = children_markdown(column, cc, counters, None, "column") {
            if !children.is_empty() {
                result.push_str(&children);
            }
        }
        if i < columns.len() - 1 {
            result.push_str("\n\n");
        }
    }
    result
}

fn convert_bookmark(block: &Json) -> String {
    let Some(payload) = model::payload(block, "bookmark") else {
        return String::new();
    };
    let url = model::string_of(payload, "url");
    let caption = model::caption_of(block);
    if caption.is_empty() {
        format!("[{url}]({url})")
    } else {
        format!("[{caption}]({url})")
    }
}

fn is_embeddable_url(url: &str) -> bool {
    url.contains("youtube.com")
        || url.contains("youtu.be")
        || url.contains("twitter.com")
        || url.contains("x.com")
}

fn convert_embed(block: &Json) -> String {
    let Some(payload) = model::payload(block, "embed") else {
        return String::new();
    };
    let url = model::string_of(payload, "url");
    let caption = model::caption_of(block);
    if is_embeddable_url(&url) {
        return format!("![{caption}]({url})");
    }
    if caption.is_empty() {
        format!("[{url}]({url})")
    } else {
        format!("[{caption}]({url})")
    }
}

fn convert_link_preview(block: &Json) -> String {
    let Some(payload) = model::payload(block, "link_preview") else {
        return String::new();
    };
    let url = model::string_of(payload, "url");
    format!("[{url}]({url})")
}

/// Media blocks: fetch through the transport and link the local copy.
fn convert_attachment_block(block: &Json, cc: &ConvCtx, block_type: &str) -> String {
    let Some(media) = model::media_of_block(block) else {
        return String::new();
    };
    let caption = model::caption_of(block);
    let is_embed = matches!(block_type, "image" | "video" | "pdf");
    let fallback = match block_type {
        "image" => "Image",
        "video" => "Video",
        "pdf" => "PDF",
        _ => "File",
    };

    // External videos on a video page stay embeds without a download.
    if block_type == "video"
        && !media.hosted
        && (media.url.contains("youtube.com") || media.url.contains("youtu.be"))
    {
        return format!("![{caption}]({})", media.url);
    }

    // The signed link was read with the page, but child pages imported in
    // between can take longer than it lives.
    let refresh_url = || {
        let id = model::block_id(block);
        if !super::is_safe_notion_id(&id) {
            return None;
        }
        let fresh = cc.client.get(cc.ctx, &format!("/blocks/{id}")).ok()?;
        model::media_of_block(&fresh).map(|media| media.url)
    };
    let site = AttachmentSite {
        client: cc.client,
        base: cc.base,
        ctx: cc.ctx,
        vault: cc.vault,
        note_folder: &cc.folder,
        page_title: &cc.page_title,
        refresh_url: &refresh_url,
    };
    attachment::download_and_format(
        &site,
        &media,
        &caption,
        is_embed,
        fallback,
        cc.download_external,
        cc.for_children_only,
    )
}

/// Child pages import recursively under the current folder and render as
/// wiki links.
fn convert_child_page(block: &Json, cc: &ConvCtx) -> String {
    let payload = model::object_of(block, "child_page");
    let mut title = model::string_of(payload, "title");
    if title.is_empty() {
        title = "Untitled".to_string();
    }
    let page_id = model::block_id(block);
    let indent = four_spaces(cc.indent);

    let params = super::FetchParams {
        page_id: &page_id,
        parent_path: &cc.folder,
        database_tag: None,
        custom_file_name: None,
        page: None,
        blocks: None,
    };
    match super::fetch_and_import_page(cc.run, cc.client, cc.ctx, cc.vault, cc.base, &params) {
        Ok(Some(path)) => {
            if cc.indent > 0 {
                format!("{indent}[[{path}]]")
            } else {
                format!("[[{path}]]")
            }
        }
        Ok(None) => {
            // No path recorded (already processed elsewhere); link by name.
            let name = crate::util::sanitize_file_name(&title, &cc.folder);
            if cc.indent > 0 {
                format!("{indent}[[{name}]]")
            } else {
                format!("[[{name}]]")
            }
        }
        Err(error) => {
            if !error.is_cancelled() {
                cc.ctx
                    .report_failed(format!("Child page {title}"), Some(error.to_string()));
            }
            format!("<!-- Failed to import child page: {error} -->")
        }
    }
}

/// Child databases defer: the placeholder is replaced with an embed of
/// the imported `.base` view once its rows are in.
fn convert_child_database(block: &Json, cc: &ConvCtx) -> String {
    let id = model::block_id(block);
    let placeholder = if cc.in_synced_block {
        richtext::placeholder("SYNCED_CHILD_DATABASE", &id)
    } else {
        richtext::placeholder("DATABASE_PLACEHOLDER", &id)
    };
    if cc.indent > 0 {
        format!("{}{placeholder}", four_spaces(cc.indent))
    } else {
        placeholder
    }
}
