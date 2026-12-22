//! Synced blocks and meeting-notes blocks.
//!
//! A synced block's content is written once as its own note (`{Page}
//! synced block.md`), and every reference — the original and its synced
//! copies — embeds that note. Child pages and databases inside the synced
//! content become `[[SYNCED_CHILD_*:id]]` placeholders that the
//! post-import pass resolves (their notes may live anywhere).

use serde_json::Value as Json;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use crate::time::FileTimes;
use crate::util;

use super::blocks::{convert_blocks, ConvCtx};
use super::model;
use super::richtext;

/// Convert a `synced_block` to an embed of its shared note.
pub(crate) fn convert_synced_block(
    block: &Json,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> String {
    let data = model::object_of(block, "synced_block");
    if data.is_null() {
        return String::new();
    }
    let synced_from = model::object_of(data, "synced_from");
    let is_original = synced_from.is_null();
    let original_id = if is_original {
        model::block_id(block)
    } else {
        model::string_of(synced_from, "block_id")
    };
    let indent = "    ".repeat(cc.indent);

    // The first reference converts; later ones reuse the same note.
    if let Some(existing) = cc.run.synced_block_path(&original_id) {
        return format!("{indent}![[{existing}]]");
    }

    match create_synced_block_file(&original_id, cc, counters) {
        Ok(path) => {
            cc.run.remember_synced_block(&original_id, &path);
            format!("{indent}![[{path}]]")
        }
        Err(error) => {
            if !error.is_cancelled() {
                let name = format!("{} synced block", cc.page_title);
                cc.ctx
                    .report_failed(format!("Synced block {name}"), Some(error.to_string()));
            }
            format!("{indent}<!-- Failed to import synced block: {error} -->")
        }
    }
}

/// Convert and write a synced block's own note; returns its path without
/// extension.
fn create_synced_block_file(
    block_id: &str,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> crate::error::Result<String> {
    // Fetch the block itself for its times and children.
    if !super::is_safe_notion_id(block_id) {
        return Err(crate::error::ImportError::invalid_data(
            "invalid Notion block id",
        ));
    }
    let retrieved = cc.client.get(cc.ctx, &format!("/blocks/{block_id}"))?;
    if block_type_of(&retrieved).is_none() {
        return Err(crate::error::ImportError::Network(format!(
            "block {block_id} came back partial; cannot process synced block"
        )));
    }
    let children = if model::has_children(&retrieved) {
        cc.run.block_children(cc.client, cc.ctx, block_id)?
    } else {
        Vec::new()
    };

    let page_title = if cc.page_title.is_empty() {
        "Page".to_string()
    } else {
        cc.page_title.clone()
    };
    let title = util::sanitize_file_name(&format!("{page_title} synced block"), &cc.folder);

    // Convert against the note's own path so its links land correctly.
    let file_name = format!("{title}.md");
    let file_path = if cc.folder.is_empty() {
        file_name.clone()
    } else {
        format!("{}/{file_name}", cc.folder)
    };
    // Mentions are linked per file, so this note collects its own.
    let mentions = RefCell::new(HashSet::new());
    let mut child_cc = cc.clone();
    child_cc.mentions = &mentions;
    child_cc.file = file_path;
    child_cc.in_synced_block = true;
    child_cc.for_children_only = false;
    child_cc.indent = 0;
    let markdown = convert_blocks(&children, &child_cc, counters);

    // Child pages/databases reached through this note resolve later, once
    // the write below has settled which file it landed in.
    let page_ids = richtext::extract_placeholder_ids(&markdown, "SYNCED_CHILD_PAGE");
    let db_ids = richtext::extract_placeholder_ids(&markdown, "SYNCED_CHILD_DATABASE");

    let mut frontmatter = serde_json::Map::new();
    frontmatter.insert("notion-id".into(), Json::from(block_id));
    let content = crate::util::serialize_front_matter(&frontmatter) + &markdown;

    let times = FileTimes {
        created_ms: model::iso_ms_of(&retrieved, "created_time"),
        modified_ms: model::iso_ms_of(&retrieved, "last_edited_time"),
    };
    let outcome = cc.base.write_note(
        cc.ctx,
        cc.vault,
        &cc.folder,
        &title,
        &content,
        crate::formats::base::NoteWrite {
            source_id: Some(block_id.to_string()),
            times,
            template_variables: None,
        },
    )?;
    if outcome.written() {
        cc.ctx.report_note_success(&title);
    }
    cc.run.record_mentions(outcome.path(), &mentions.borrow());
    let path_without_ext = outcome
        .path()
        .strip_suffix(".md")
        .unwrap_or(outcome.path())
        .to_string();
    cc.run
        .note_synced_children(&path_without_ext, page_ids, db_ids);
    Ok(path_without_ext)
}

fn block_type_of(block: &Json) -> Option<&str> {
    block.get("type").and_then(Json::as_str)
}

/// Notion's meeting-notes block (`transcription` on older API versions):
/// three optional sections rendered under headings.
pub(crate) fn convert_meeting_notes(
    block: &Json,
    cc: &ConvCtx,
    counters: &mut HashMap<usize, usize>,
) -> String {
    let key = model::block_type(block).unwrap_or_default();
    let notes = model::object_of(block, key);
    let title = richtext::convert_rich_text(model::array_of(notes, "title"), Some(cc.mentions))
        .trim()
        .to_string();
    let short_id: String = model::block_id(block).chars().take(8).collect();
    let name = if title.is_empty() {
        format!("Untitled meeting {short_id}")
    } else {
        title.clone()
    };

    // Content is unavailable until the notes are ready.
    let status = model::string_of(notes, "status");
    if !status.is_empty() && status != "notes_ready" {
        cc.ctx.report_skipped(
            format!("Meeting notes {name}"),
            Some(format!("notes are {status}; content is not available yet")),
        );
        return if title.is_empty() {
            String::new()
        } else {
            format!("## {title}")
        };
    }

    let section_level = if title.is_empty() { "##" } else { "###" };
    let mut parts: Vec<String> = Vec::new();
    if !title.is_empty() {
        parts.push(format!("## {title}"));
    }

    const SECTIONS: [(&str, &str); 3] = [
        ("summary_block_id", "Summary"),
        ("notes_block_id", "Notes"),
        ("transcript_block_id", "Transcript"),
    ];
    for (section_key, heading) in SECTIONS {
        let section_id = model::string_of(model::object_of(notes, "children"), section_key);
        if section_id.is_empty() {
            continue;
        }
        let children = match cc.run.block_children(cc.client, cc.ctx, &section_id) {
            Ok(children) => children,
            Err(error) => {
                if !error.is_cancelled() {
                    cc.ctx.report_failed(
                        format!("Meeting notes section of {name}"),
                        Some(error.to_string()),
                    );
                }
                continue;
            }
        };
        if children.is_empty() {
            continue;
        }
        // Number lists independently in each section.
        let mut fresh_counters = HashMap::new();
        let mut section_cc = cc.clone();
        section_cc.indent = 0;
        let content = convert_blocks(&children, &section_cc, &mut fresh_counters);
        if content.trim().is_empty() {
            continue;
        }
        parts.push(format!("{section_level} {heading}"));
        parts.push(content);
    }
    let _ = counters; // the page's numbering continues after the block
    parts.join("\n\n")
}
