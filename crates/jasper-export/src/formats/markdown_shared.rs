//! Shared Markdown export pipeline used by both folder and zip exporters.

use crate::context::ExportContext;
use crate::error::{ExportError, Result};
use crate::markdown::{rewrite_note_markdown, VaultIndex};
use crate::options::{ExportOptions, WikilinkMode};
use crate::reader::{select_scope_files, VaultReader};
use crate::sink::ExportSink;
use std::collections::{BTreeMap, BTreeSet};

fn flattened_name(rel_path: &str, used: &mut BTreeSet<String>) -> String {
    let base = rel_path.rsplit('/').next().unwrap_or(rel_path);
    if used.insert(base.to_ascii_lowercase()) {
        return base.to_string();
    }
    let (stem, ext) = match base.rfind('.') {
        Some(idx) if idx > 0 => (&base[..idx], &base[idx..]),
        _ => (base, ""),
    };
    for n in 1..10_000u32 {
        let candidate = format!("{stem} {n}{ext}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base.to_string()
}

pub(crate) fn note_title_from_path(rel_path: &str) -> String {
    let file = rel_path.rsplit('/').next().unwrap_or(rel_path);
    file.strip_suffix(".md")
        .or_else(|| file.strip_suffix(".MD"))
        .unwrap_or(file)
        .to_string()
}

/// Export selected Markdown notes and referenced attachments into `sink`.
pub fn export_markdown_into_sink(
    ctx: &ExportContext,
    reader: &dyn VaultReader,
    opts: &ExportOptions,
    sink: &dyn ExportSink,
) -> Result<()> {
    let entries = reader.list_files()?;
    let notes = select_scope_files(&entries, &opts.scope, true)?;
    if notes.is_empty() {
        ctx.report_message("No markdown notes matched the selected scope.");
        return sink.finish();
    }

    let index = VaultIndex::from_entries(&entries);
    let mut note_out_map: BTreeMap<String, String> = BTreeMap::new();
    let mut used_note_names = BTreeSet::new();
    for entry in &notes {
        let out_rel = if opts.flatten_folders {
            flattened_name(&entry.rel_path, &mut used_note_names)
        } else {
            entry.rel_path.clone()
        };
        note_out_map.insert(entry.rel_path.clone(), out_rel);
    }

    let assets_dir = opts
        .attachments_folder
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("assets")
        .trim_matches('/')
        .to_string();

    let keep_wikilinks = opts.wikilink_mode == WikilinkMode::KeepWikilinks;
    let mut attachment_out_map: BTreeMap<String, String> = BTreeMap::new();
    let mut used_asset_names = BTreeSet::new();
    let total = notes.len() as u64;
    ctx.report_progress(0, total);

    for (idx, entry) in notes.iter().enumerate() {
        if ctx.should_stop() {
            return Err(ExportError::Cancelled);
        }
        ctx.status(format!("Exporting {}", entry.rel_path));
        let out_rel = &note_out_map[&entry.rel_path];
        let raw = match reader.read_text(&entry.rel_path) {
            Ok(text) => text,
            Err(err) => {
                ctx.report_failed_err(&entry.rel_path, err);
                ctx.report_progress(idx as u64 + 1, total);
                continue;
            }
        };

        let title = note_title_from_path(&entry.rel_path);
        let h1 = if opts.title_as_h1 {
            Some(title.as_str())
        } else {
            None
        };

        // Plan target output path once per referenced attachment so links and
        // written files always agree on the exact deduplicated filename.
        let mut new_attachments: Vec<(String, String)> = Vec::new();
        let rewritten = rewrite_note_markdown(
            &raw,
            &entry.rel_path,
            out_rel,
            &index,
            opts.wikilink_mode,
            opts.frontmatter_mode,
            h1,
            &mut |vault_rel, is_attachment| {
                if !is_attachment {
                    let mapped = note_out_map.get(vault_rel).map(String::as_str);
                    return Some(mapped.unwrap_or(vault_rel).to_string());
                }
                if !opts.include_attachments || keep_wikilinks {
                    return Some(vault_rel.to_string());
                }
                if let Some(existing) = attachment_out_map.get(vault_rel) {
                    return Some(existing.clone());
                }
                let asset_name = flattened_name(vault_rel, &mut used_asset_names);
                let out_path = if assets_dir.is_empty() {
                    asset_name
                } else {
                    format!("{assets_dir}/{asset_name}")
                };
                attachment_out_map.insert(vault_rel.to_string(), out_path.clone());
                new_attachments.push((vault_rel.to_string(), out_path.clone()));
                Some(out_path)
            },
        );
        // A kept `[[name]]` or `[[folder/name]]` only finds the file where the
        // vault has it, so nothing is moved in this mode.
        if keep_wikilinks && opts.include_attachments {
            for att in &rewritten.attachments {
                if !attachment_out_map.contains_key(att) {
                    attachment_out_map.insert(att.clone(), att.clone());
                    new_attachments.push((att.clone(), att.clone()));
                }
            }
        }

        // Write attachments before/alongside the note (skip errors per-item).
        for (att_rel, out_path) in new_attachments {
            match reader.read_bytes(&att_rel) {
                Ok(bytes) => {
                    if let Err(err) = sink.write_file(&out_path, &bytes) {
                        ctx.report_failed_err(&att_rel, err);
                    } else {
                        ctx.report_attachment_success(&out_path);
                    }
                }
                Err(err) => ctx.report_failed_err(&att_rel, err),
            }
        }

        if let Err(err) = sink.write_file(out_rel, rewritten.markdown.as_bytes()) {
            ctx.report_failed_err(&entry.rel_path, err);
        } else {
            ctx.report_note_success(out_rel);
        }
        ctx.report_progress(idx as u64 + 1, total);
    }

    sink.finish()
}
