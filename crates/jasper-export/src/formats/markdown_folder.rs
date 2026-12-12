//! Standard Markdown folder exporter.

use crate::context::ExportContext;
use crate::error::Result;
use crate::formats::markdown_shared::export_markdown_into_sink;
use crate::formats::{DestinationKind, ExportFormatId, FormatExporter};
use crate::options::ExportOptions;
use crate::reader::VaultReader;
use crate::sink::FsExportSink;
use std::path::Path;

pub struct MarkdownFolderExporter;

impl FormatExporter for MarkdownFolderExporter {
    fn id(&self) -> ExportFormatId {
        ExportFormatId::MarkdownFolder
    }

    fn destination_kind(&self) -> DestinationKind {
        DestinationKind::Folder
    }

    fn default_extension(&self) -> &'static str {
        ""
    }

    fn description(&self) -> &'static str {
        "Folder of standard Markdown files with relative links and attachments."
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()> {
        let sink = FsExportSink::new(dest_path)?;
        export_markdown_into_sink(ctx, reader, opts, &sink)
    }
}
