//! The local Apple Notes database.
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

/// Importer for Apple Notes.
pub struct AppleNotesImporter;

impl FormatImporter for AppleNotesImporter {
    fn id(&self) -> FormatId {
        FormatId::AppleNotes
    }

    fn extensions(&self) -> &'static [&'static str] {
        &[]
    }

    fn default_output_folder(&self) -> &'static str {
        "Apple Notes"
    }

    fn description(&self) -> &'static str {
        "The local Apple Notes database."
    }

    fn import(
        &self,
        _ctx: &ImportContext,
        _source: &SourceRoot,
        _opts: &ImportOptions,
        _vault: &dyn VaultWriter,
    ) -> Result<()> {
        Err(ImportError::Unsupported(format!(
            "Apple Notes importer has not been ported yet"
        )))
    }
}
