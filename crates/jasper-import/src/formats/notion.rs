//! Notion HTML/zip exports.
//!
//! Status: **stub** — awaiting its conversion port. Runners receive
//! Returns `Unsupported` until the conversion port lands.
//!
//! Reference conversion logic lives in the archived upstream import
//! research bundle archived from the upstream importer project
//! (plus its sibling directory when one exists).

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

/// Importer for Notion export.
pub struct NotionImporter;

impl FormatImporter for NotionImporter {
    fn id(&self) -> FormatId {
        FormatId::Notion
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }

    fn default_output_folder(&self) -> &'static str {
        "Notion"
    }

    fn description(&self) -> &'static str {
        "Notion HTML/zip exports."
    }

    fn import(
        &self,
        _ctx: &ImportContext,
        _source: &SourceRoot,
        _opts: &ImportOptions,
        _vault: &dyn VaultWriter,
    ) -> Result<()> {
        Err(ImportError::Unsupported(format!(
            "Notion export importer has not been ported yet"
        )))
    }
}
