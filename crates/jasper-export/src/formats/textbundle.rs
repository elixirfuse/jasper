//! TextBundle (.textbundle folder) and TextPack (.textpack zip) exporters.

use crate::context::ExportContext;
use crate::error::{ExportError, Result};
use crate::formats::markdown_shared::note_title_from_path;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::markdown::{rewrite_note_markdown, VaultIndex};
use crate::options::{ExportOptions, WikilinkMode};
use crate::reader::{select_scope_files, VaultFileEntry, VaultReader};
use crate::sink::{ExportSink, FsExportSink};
use std::collections::BTreeSet;
use std::path::Path;

pub struct TextbundleExporter;
pub struct TextpackExporter;

fn info_json_bytes() -> Vec<u8> {
    serde_json::to_vec_pretty(&serde_json::json!({
        "version": 2,
        "type": "net.daringfireball.markdown",
        "transient": false,
        "creatorIdentifier": "com.jasper.app",
    }))
    .unwrap_or_default()
}

fn unique_bundle_name(title: &str, used: &mut BTreeSet<String>) -> String {
    let clean = title
        .replace(['/', '\\', ':', '\0'], "_")
        .trim()
        .to_string();
    let base = if clean.is_empty() {
        "Untitled".to_string()
    } else {
        clean
    };
    if used.insert(base.to_ascii_lowercase()) {
        return format!("{base}.textbundle");
    }
    for n in 1..10_000u32 {
        let cand = format!("{base} {n}");
        if used.insert(cand.to_ascii_lowercase()) {
            return format!("{cand}.textbundle");
        }
    }
    format!("{base}.textbundle")
}

fn unique_asset_name(vault_rel: &str, used: &mut BTreeSet<String>) -> String {
    let base = vault_rel.rsplit('/').next().unwrap_or("attachment");
    if used.insert(base.to_ascii_lowercase()) {
        return base.to_string();
    }
    let (stem, ext) = match base.rfind('.') {
        Some(idx) if idx > 0 => (&base[..idx], &base[idx..]),
        _ => (base, ""),
    };
    for n in 1..10_000u32 {
        let cand = format!("{stem}_{n}{ext}");
        if used.insert(cand.to_ascii_lowercase()) {
            return cand;
        }
    }
    base.to_string()
}

fn write_single_bundle(
    ctx: &ExportContext,
    reader: &dyn VaultReader,
    entry: &VaultFileEntry,
    index: &VaultIndex,
    opts: &ExportOptions,
    sink: &dyn ExportSink,
    bundle_prefix: &str,
) -> Result<()> {
    let raw = reader.read_text(&entry.rel_path)?;
    let title = note_title_from_path(&entry.rel_path);
    let h1 = if opts.title_as_h1 {
        Some(title.as_str())
    } else {
        None
    };

    let mut used_assets = BTreeSet::new();
    let mut asset_names = std::collections::BTreeMap::new();
    let wikilink_mode = if opts.wikilink_mode == WikilinkMode::KeepWikilinks {
        WikilinkMode::StandardMarkdown
    } else {
        opts.wikilink_mode
    };

    let mut planned_attachments: Vec<(String, String)> = Vec::new();
    let rewritten = rewrite_note_markdown(
        &raw,
        &entry.rel_path,
        "text.markdown",
        index,
        wikilink_mode,
        opts.frontmatter_mode,
        h1,
        &mut |vault_rel, is_attachment| {
            if !is_attachment || !opts.include_attachments {
                return Some(vault_rel.to_string());
            }
            if let Some(existing) = asset_names.get(vault_rel) {
                return Some(format!("assets/{existing}"));
            }
            let name = unique_asset_name(vault_rel, &mut used_assets);
            asset_names.insert(vault_rel.to_string(), name.clone());
            planned_attachments.push((vault_rel.to_string(), name.clone()));
            Some(format!("assets/{name}"))
        },
    );

    let join = |rel: &str| {
        if bundle_prefix.is_empty() {
            rel.to_string()
        } else {
            format!("{bundle_prefix}/{rel}")
        }
    };

    sink.write_file(&join("info.json"), &info_json_bytes())?;
    sink.write_file(&join("text.markdown"), rewritten.markdown.as_bytes())?;

    for (att_rel, asset_name) in planned_attachments {
        match reader.read_bytes(&att_rel) {
            Ok(bytes) => {
                let target = join(&format!("assets/{asset_name}"));
                if let Err(err) = sink.write_file(&target, &bytes) {
                    ctx.report_failed_err(&att_rel, err);
                } else {
                    ctx.report_attachment_success(&target);
                }
            }
            Err(err) => ctx.report_failed_err(&att_rel, err),
        }
    }
    ctx.report_note_success(&entry.rel_path);
    Ok(())
}

impl FormatExporter for TextbundleExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::Textbundle
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::Folder
    }

    fn default_extension(&self) -> &'static str {
        "textbundle"
    }

    fn description(&self) -> &'static str {
        "TextBundle v2 (.textbundle) folders with markdown and bundled assets."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let entries = reader.list_files()?;
        let notes = select_scope_files(&entries, &opts.scope, true)?;
        if notes.is_empty() {
            ctx.report_message("No markdown notes matched the selected scope.");
            return Ok(());
        }
        let index = VaultIndex::from_entries(&entries);
        let sink = FsExportSink::new(dest_path)?;
        let direct_bundle = notes.len() == 1
            && dest_path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("textbundle"));

        let mut used_bundles = BTreeSet::new();
        let total = notes.len() as u64;
        ctx.report_progress(0, total);
        for (idx, entry) in notes.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            ctx.status(format!("Bundling {}", entry.rel_path));
            let prefix = if direct_bundle {
                String::new()
            } else {
                unique_bundle_name(&note_title_from_path(&entry.rel_path), &mut used_bundles)
            };
            if let Err(err) = write_single_bundle(ctx, reader, entry, &index, opts, &sink, &prefix)
            {
                ctx.report_failed_err(&entry.rel_path, err);
            }
            ctx.report_progress(idx as u64 + 1, total);
        }
        sink.finish()
    }
}

impl FormatExporter for TextpackExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::Textpack
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "textpack"
    }

    fn description(&self) -> &'static str {
        "Compressed TextPack (.textpack) archive for Bear, Ulysses, and iA Writer."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        #[cfg(feature = "zip")]
        {
            let entries = reader.list_files()?;
            let notes = select_scope_files(&entries, &opts.scope, true)?;
            if notes.is_empty() {
                return Err(ExportError::InvalidData(
                    "no markdown notes matched the selected scope".into(),
                ));
            }
            let index = VaultIndex::from_entries(&entries);
            let sink = crate::sink::ZipExportSink::new(dest_path)?;
            let single = notes.len() == 1;
            let mut used_bundles = BTreeSet::new();
            let total = notes.len() as u64;
            ctx.report_progress(0, total);
            for (idx, entry) in notes.iter().enumerate() {
                if ctx.should_stop() {
                    return Err(ExportError::Cancelled);
                }
                ctx.status(format!("Packing {}", entry.rel_path));
                let prefix = if single {
                    String::new()
                } else {
                    unique_bundle_name(&note_title_from_path(&entry.rel_path), &mut used_bundles)
                };
                if let Err(err) =
                    write_single_bundle(ctx, reader, entry, &index, opts, &sink, &prefix)
                {
                    ctx.report_failed_err(&entry.rel_path, err);
                }
                ctx.report_progress(idx as u64 + 1, total);
            }
            sink.finish()
        }
        #[cfg(not(feature = "zip"))]
        {
            let _ = (ctx, reader, opts, dest_path);
            Err(ExportError::Unsupported(
                "compiled without zip support".into(),
            ))
        }
    }
}
