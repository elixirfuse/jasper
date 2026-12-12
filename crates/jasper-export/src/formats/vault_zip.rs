//! Full lossless vault backup archive (.zip).

use crate::context::ExportContext;
use crate::error::Result;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::options::ExportOptions;
use crate::reader::VaultReader;
use std::path::Path;

pub struct VaultZipExporter;

impl FormatExporter for VaultZipExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::VaultZip
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "zip"
    }

    fn description(&self) -> &'static str {
        "Lossless .zip backup preserving all notes, canvases, bases, and attachments."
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
            use crate::error::ExportError;
            use crate::reader::select_scope_files;
            use crate::sink::{ExportSink, ZipExportSink};

            let entries = reader.list_files()?;
            let selected = select_scope_files(&entries, &opts.scope, false)?;
            let sink = ZipExportSink::new(dest_path)?;
            let total = selected.len() as u64;
            ctx.report_progress(0, total);

            for (idx, entry) in selected.iter().enumerate() {
                if ctx.should_stop() {
                    return Err(ExportError::Cancelled);
                }
                ctx.status(format!("Archiving {}", entry.rel_path));
                match reader.read_bytes(&entry.rel_path) {
                    Ok(bytes) => {
                        if let Err(err) = sink.write_file(&entry.rel_path, &bytes) {
                            ctx.report_failed_err(&entry.rel_path, err);
                        } else if entry.is_markdown {
                            ctx.report_note_success(&entry.rel_path);
                        } else {
                            ctx.report_attachment_success(&entry.rel_path);
                        }
                    }
                    Err(err) => ctx.report_failed_err(&entry.rel_path, err),
                }
                ctx.report_progress(idx as u64 + 1, total);
            }
            sink.finish()
        }
        #[cfg(not(feature = "zip"))]
        {
            let _ = (ctx, reader, opts, dest_path);
            Err(crate::error::ExportError::Unsupported(
                "compiled without zip support".into(),
            ))
        }
    }
}
