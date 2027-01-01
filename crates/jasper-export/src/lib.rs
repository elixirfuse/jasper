//! # jasper-export
//!
//! Portable export engine for Jasper: converts vault notes and attachments
//! into standard Markdown, HTML, TextBundle/TextPack, Evernote ENEX, JSON,
//! CSV, and full vault backup archives.

#![forbid(unsafe_code)]

pub mod context;
pub mod error;
pub mod formats;
pub mod html_render;
pub mod markdown;
pub mod md_links;
pub mod options;
pub mod reader;
pub mod sink;

pub use context::{ExportContext, ExportHooks, ExportLogEntry, ExportStats};
pub use error::{ExportError, LogOutcome, Result};
pub use formats::{exporter_for, DestinationKind, ExportFormatId, FormatExporter};
pub use options::{ExportOptions, ExportScope, FrontmatterMode, WikilinkMode};
pub use reader::{FsVaultReader, MemoryVaultReader, VaultFileEntry, VaultReader};
pub use sink::{ExportSink, FsExportSink, MemoryExportSink, SingleFileSink};

/// Version of the export engine.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
