//! Structured JSON archive exporter.

use crate::context::ExportContext;
use crate::error::{ExportError, Result};
use crate::formats::markdown_shared::note_title_from_path;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::markdown::{parse_note, rewrite_note_markdown, VaultIndex};
use crate::options::{ExportOptions, FrontmatterMode};
use crate::reader::{select_scope_files, VaultReader};
use crate::sink::SingleFileSink;
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

pub struct JsonExporter;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedJsonNote {
    path: String,
    title: String,
    frontmatter: BTreeMap<String, serde_json::Value>,
    tags: Vec<String>,
    outgoing_links: Vec<String>,
    attachments: Vec<String>,
    body: String,
    created_ms: Option<i64>,
    modified_ms: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExportedJsonBundle {
    schema_version: u32,
    exported_at_ms: i64,
    vault_name: String,
    notes: Vec<ExportedJsonNote>,
}

impl FormatExporter for JsonExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::Json
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "json"
    }

    fn description(&self) -> &'static str {
        "Structured JSON bundle with frontmatter, tags, links, and note bodies."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let entries = reader.list_files()?;
        let selected = select_scope_files(&entries, &opts.scope, true)?;
        let index = VaultIndex::from_entries(&entries);
        let total = selected.len() as u64;
        ctx.report_progress(0, total);

        let mut notes = Vec::with_capacity(selected.len());
        for (idx, entry) in selected.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            ctx.status(format!("Serializing {}", entry.rel_path));
            let raw = match reader.read_text(&entry.rel_path) {
                Ok(t) => t,
                Err(err) => {
                    ctx.report_failed_err(&entry.rel_path, err);
                    ctx.report_progress(idx as u64 + 1, total);
                    continue;
                }
            };
            let parsed = parse_note(&raw);
            let rewritten = rewrite_note_markdown(
                &raw,
                &entry.rel_path,
                &entry.rel_path,
                &index,
                opts.wikilink_mode,
                FrontmatterMode::Strip,
                None,
                &mut |vault_rel, _| Some(vault_rel.to_string()),
            );
            notes.push(ExportedJsonNote {
                path: entry.rel_path.clone(),
                title: note_title_from_path(&entry.rel_path),
                frontmatter: parsed.properties,
                tags: parsed.tags,
                outgoing_links: rewritten.outgoing_links,
                attachments: rewritten.attachments,
                body: rewritten.markdown,
                created_ms: entry.created_ms,
                modified_ms: entry.modified_ms,
            });
            ctx.report_note_success(&entry.rel_path);
            ctx.report_progress(idx as u64 + 1, total);
        }

        let exported_at_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let bundle = ExportedJsonBundle {
            schema_version: 1,
            exported_at_ms,
            vault_name: reader.vault_name().to_string(),
            notes,
        };
        let bytes = serde_json::to_vec_pretty(&bundle)
            .map_err(|e| ExportError::InvalidData(format!("JSON serialize failed: {e}")))?;
        SingleFileSink::write(dest_path, &bytes)
    }
}
