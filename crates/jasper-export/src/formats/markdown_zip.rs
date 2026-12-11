//! Standard Markdown zip archive exporter.

use crate::context::ExportContext;
use crate::error::Result;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::options::ExportOptions;
use crate::reader::VaultReader;
use std::path::Path;

pub struct MarkdownZipExporter;

impl FormatExporter for MarkdownZipExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::MarkdownZip
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::File
    }

    fn default_extension(&self) -> &'static str {
        "zip"
    }

    fn description(&self) -> &'static str {
        "Compressed .zip archive of standard Markdown notes and attachments."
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
            let sink = crate::sink::ZipExportSink::new(dest_path)?;
            crate::formats::markdown_shared::export_markdown_into_sink(ctx, reader, opts, &sink)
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
