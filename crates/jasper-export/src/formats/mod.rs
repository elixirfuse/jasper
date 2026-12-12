//! Export format registry and dispatch.

pub mod csv;
pub mod evernote_enex;
pub mod html;
pub mod json;
pub mod markdown_folder;
pub mod markdown_shared;
pub mod markdown_zip;
pub mod textbundle;
pub mod vault_zip;

use crate::context::ExportContext;
use crate::error::Result;
use crate::options::ExportOptions;
use crate::reader::VaultReader;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Whether an exporter writes to a single output file or an output folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DestinationKind {
    File,
    Folder,
}

/// Every export format supported by `jasper-export`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExportFormatId {
    MarkdownFolder,
    MarkdownZip,
    Html,
    HtmlFolder,
    Textbundle,
    Textpack,
    EvernoteEnex,
    Json,
    Csv,
    VaultZip,
}

impl ExportFormatId {
    pub fn all() -> &'static [ExportFormatId] {
        &[
            ExportFormatId::MarkdownFolder,
            ExportFormatId::MarkdownZip,
            ExportFormatId::Html,
            ExportFormatId::HtmlFolder,
            ExportFormatId::Textbundle,
            ExportFormatId::Textpack,
            ExportFormatId::EvernoteEnex,
            ExportFormatId::Json,
            ExportFormatId::Csv,
            ExportFormatId::VaultZip,
        ]
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().iter().copied().find(|f| f.id() == id)
    }

    pub fn id(&self) -> &'static str {
        match self {
            ExportFormatId::MarkdownFolder => "markdown-folder",
            ExportFormatId::MarkdownZip => "markdown-zip",
            ExportFormatId::Html => "html",
            ExportFormatId::HtmlFolder => "html-folder",
            ExportFormatId::Textbundle => "textbundle",
            ExportFormatId::Textpack => "textpack",
            ExportFormatId::EvernoteEnex => "evernote-enex",
            ExportFormatId::Json => "json",
            ExportFormatId::Csv => "csv",
            ExportFormatId::VaultZip => "vault-zip",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ExportFormatId::MarkdownFolder => "Markdown folder",
            ExportFormatId::MarkdownZip => "Markdown archive (.zip)",
            ExportFormatId::Html => "HTML (single file)",
            ExportFormatId::HtmlFolder => "HTML site (folder)",
            ExportFormatId::Textbundle => "TextBundle (.textbundle)",
            ExportFormatId::Textpack => "TextPack (.textpack)",
            ExportFormatId::EvernoteEnex => "Evernote (.enex)",
            ExportFormatId::Json => "JSON archive (.json)",
            ExportFormatId::Csv => "CSV table (.csv)",
            ExportFormatId::VaultZip => "Vault backup (.zip)",
        }
    }
}

/// One exportable format.
pub trait FormatExporter: Send + Sync {
    fn id(&self) -> ExportFormatId;
    fn destination_kind(&self) -> DestinationKind;
    fn default_extension(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn supports_multi_note(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext,
        reader: &dyn VaultReader,
        opts: &ExportOptions,
        dest_path: &Path,
    ) -> Result<()>;
}

/// Construct the exporter for a format id.
pub fn exporter_for(id: ExportFormatId) -> Box<dyn FormatExporter> {
    match id {
        ExportFormatId::MarkdownFolder => Box::new(markdown_folder::MarkdownFolderExporter),
        ExportFormatId::MarkdownZip => Box::new(markdown_zip::MarkdownZipExporter),
        ExportFormatId::Html => Box::new(html::HtmlFileExporter),
        ExportFormatId::HtmlFolder => Box::new(html::HtmlFolderExporter),
        ExportFormatId::Textbundle => Box::new(textbundle::TextbundleExporter),
        ExportFormatId::Textpack => Box::new(textbundle::TextpackExporter),
        ExportFormatId::EvernoteEnex => Box::new(evernote_enex::EvernoteEnexExporter),
        ExportFormatId::Json => Box::new(json::JsonExporter),
        ExportFormatId::Csv => Box::new(csv::CsvExporter),
        ExportFormatId::VaultZip => Box::new(vault_zip::VaultZipExporter),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_is_complete() {
        for id in ExportFormatId::all() {
            let exp = exporter_for(*id);
            assert_eq!(exp.id(), *id);
            assert_eq!(ExportFormatId::from_id(id.id()), Some(*id));
            assert!(!id.label().is_empty());
        }
        assert_eq!(ExportFormatId::all().len(), 10);
    }
}
