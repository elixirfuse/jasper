//! RFC 4180 CSV exporter (one row per note, frontmatter columns + body).

use crate::context::ExportContext;
use crate::error::Result;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::options::ExportOptions;
use crate::reader::VaultReader;
use std::path::Path;

pub struct CsvExporter;

impl FormatExporter for CsvExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::Csv
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "csv"
    }

    fn description(&self) -> &'static str {
        "Spreadsheet-ready CSV table of note titles, properties, tags, and content."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        #[cfg(feature = "csv")]
        {
            engine::export_csv(ctx, reader, opts, dest_path)
        }
        #[cfg(not(feature = "csv"))]
        {
            let _ = (ctx, reader, opts, dest_path);
            Err(crate::error::ExportError::Unsupported(
                "compiled without csv support".into(),
            ))
        }
    }
}

#[cfg(feature = "csv")]
mod engine {
    use crate::context::ExportContext;
    use crate::error::{ExportError, Result};
    use crate::formats::markdown_shared::note_title_from_path;
    use crate::markdown::{frontmatter_title, parse_note};
    use crate::options::ExportOptions;
    use crate::reader::{select_scope_files, VaultReader};
    use crate::sink::SingleFileSink;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    fn json_cell(val: &serde_json::Value) -> String {
        match val {
            serde_json::Value::Null => String::new(),
            serde_json::Value::Bool(b) => b.to_string(),
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::String(s) => s.clone(),
            serde_json::Value::Array(items) => items
                .iter()
                .map(json_cell)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", "),
            serde_json::Value::Object(_) => val.to_string(),
        }
    }

    /// Mark a cell a spreadsheet would run as a formula with a leading `'`, as
    /// `_neutralizeFormula` does for Bases. Marks already there count too, so the
    /// CSV importer (`unmark_formula`) can take exactly one off again.
    fn neutralize_formula(cell: String) -> String {
        let text = cell.trim_start_matches('\'');
        let number = text.strip_prefix(['+', '-']).is_some_and(|n| {
            let (int, frac) = n.split_once('.').unwrap_or((n, "0"));
            [int, frac]
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        });
        if text.starts_with(['=', '+', '-', '@', '\t', '\r']) && !number {
            format!("'{cell}")
        } else {
            cell
        }
    }

    pub fn export_csv(
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let csv_opts = opts.options_for("csv");
        let include_content = ExportOptions::bool_option(&csv_opts, "includeContent", true);

        let entries = reader.list_files()?;
        let selected = select_scope_files(&entries, &opts.scope, true)?;
        let total = selected.len() as u64;
        ctx.report_progress(0, total);

        struct RowData {
            title: String,
            path: String,
            tags: String,
            props: BTreeMap<String, serde_json::Value>,
            content: String,
        }

        let mut rows = Vec::with_capacity(selected.len());
        let mut extra_keys = BTreeSet::new();

        for (idx, entry) in selected.iter().enumerate() {
            if ctx.should_stop() {
                return Err(ExportError::Cancelled);
            }
            ctx.status(format!("Reading {}", entry.rel_path));
            let raw = match reader.read_text(&entry.rel_path) {
                Ok(t) => t,
                Err(err) => {
                    ctx.report_failed_err(&entry.rel_path, err);
                    ctx.report_progress(idx as u64 + 1, total);
                    continue;
                }
            };
            let parsed = parse_note(&raw);
            for k in parsed.properties.keys() {
                if !matches!(k.as_str(), "title" | "tags" | "tag") {
                    extra_keys.insert(k.clone());
                }
            }
            rows.push(RowData {
                title: frontmatter_title(&parsed.properties)
                    .unwrap_or_else(|| note_title_from_path(&entry.rel_path)),
                path: entry.rel_path.clone(),
                tags: parsed.tags.join(", "),
                props: parsed.properties,
                content: parsed.body.trim_start().to_string(),
            });
            ctx.report_note_success(&entry.rel_path);
            ctx.report_progress(idx as u64 + 1, total);
        }

        let mut wtr = csv::Writer::from_writer(Vec::new());
        let mut header = vec!["Title".to_string(), "Path".to_string(), "Tags".to_string()];
        header.extend(extra_keys.iter().cloned());
        if include_content {
            header.push("Content".to_string());
        }
        wtr.write_record(header.into_iter().map(neutralize_formula))
            .map_err(|e| ExportError::Io(std::io::Error::other(e.to_string())))?;

        for row in rows {
            let mut rec = vec![row.title, row.path, row.tags];
            for k in &extra_keys {
                let cell = row.props.get(k).map(json_cell).unwrap_or_default();
                rec.push(cell);
            }
            if include_content {
                rec.push(row.content);
            }
            wtr.write_record(rec.into_iter().map(neutralize_formula))
                .map_err(|e| ExportError::Io(std::io::Error::other(e.to_string())))?;
        }
        let bytes = wtr
            .into_inner()
            .map_err(|e| ExportError::Io(std::io::Error::other(e.to_string())))?;
        SingleFileSink::write(dest_path, &bytes)
    }
}
