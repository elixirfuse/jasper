//! Apple Journal exported entries (port of the reference importer's
//! `apple-journal.ts` plus its `convert.ts` helper).
//!
//! The Journal app's "Export" writes one presentation HTML page per entry
//! to iCloud Drive (plus an `index.html` that is not an entry). Each page
//! converts to one note in the `Journal` folder: the reflection prompt and
//! body paragraphs become the note body, and the asset grid's overlay
//! tokens (state of mind, contacts, locations, activity, media) become
//! typed frontmatter lists, gated by the per-format `frontMatterEnabled`
//! option (default on). The header date is written either way.
//!
//! Photos, live photos and videos are not copied: the export pages only
//! reference the files, so no property is written naming something the
//! import did not bring across.

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

mod convert;

#[cfg(test)]
#[path = "hostile_tests.rs"]
mod hostile_tests;
#[cfg(test)]
#[path = "apple_journal_tests.rs"]
mod tests;

/// The key under [`ImportOptions::format_options`] this format reads.
const OPTIONS_KEY: &str = "apple-journal";
/// Whether the asset grid's tokens are written as frontmatter.
const FRONT_MATTER_OPTION: &str = "frontMatterEnabled";
/// The export's table-of-contents page; present in every export, never an
/// entry.
const INDEX_PAGE_NAME: &str = "index.html";
/// Skip reason for the index page (matches the reference's wording).
const INDEX_SKIP_REASON: &str = "index file is not a journal entry";

/// Importer for Apple Journal exported entry pages.
pub struct AppleJournalImporter;

impl FormatImporter for AppleJournalImporter {
    fn id(&self) -> FormatId {
        FormatId::AppleJournal
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["htm", "html"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Journal"
    }

    fn description(&self) -> &'static str {
        "Apple Journal exported entry pages (.htm/.html)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let format_options = opts.options_for(OPTIONS_KEY);
        let front_matter_enabled =
            ImportOptions::bool_option(&format_options, FRONT_MATTER_OPTION, true);
        let base = ImporterBase::new(FormatId::AppleJournal, opts);
        let folder = base.resolve_output_folder(vault, Self.default_output_folder())?;

        let files = source.files();
        let total = files.len() as u64;
        ctx.report_progress(0, total);
        for (index, file) in files.iter().enumerate() {
            if ctx.should_stop() {
                return Ok(());
            }

            if file.name == INDEX_PAGE_NAME {
                ctx.report_skipped(&file.fullpath, Some(INDEX_SKIP_REASON.to_string()));
                ctx.report_progress(index as u64 + 1, total);
                continue;
            }
            // The reference only ever receives chooser-filtered pages;
            // anything else in a picked tree is not an entry.
            if !matches!(file.extension.as_str(), "htm" | "html") {
                continue;
            }

            ctx.status(format!("Importing note {}", file.basename));
            match import_entry(ctx, &base, vault, &folder, file, front_matter_enabled) {
                Ok(imported) => {
                    if imported {
                        ctx.report_note_success(&file.fullpath);
                    }
                }
                Err(err) => ctx.report_failed_err(&file.fullpath, err),
            }
            ctx.report_progress(index as u64 + 1, total);
        }
        Ok(())
    }
}

/// Convert one entry page and write its note. `Ok(true)` when a note was
/// written (fresh or updated).
fn import_entry(
    ctx: &ImportContext,
    base: &ImporterBase,
    vault: &dyn VaultWriter,
    folder: &str,
    file: &SourceFile,
    front_matter_enabled: bool,
) -> Result<bool> {
    let html = file.read_text()?;
    let md_content = convert::convert_journal_entry(&html, front_matter_enabled);
    let outcome = base.write_note(
        ctx,
        vault,
        folder,
        &file.basename,
        &md_content,
        NoteWrite {
            source_id: None,
            times: file.times(),
            template_variables: None,
        },
    )?;
    Ok(outcome.written())
}

/// The default import path the desktop file chooser pre-fills on macOS:
/// the Journal app's iCloud Drive export folder, when it exists. Hosts on
/// other platforms (or without the folder) get nothing to pre-fill.
pub fn detect_default_entries_path() -> Option<String> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let home = std::env::var_os("HOME")?;
    let candidate = std::path::PathBuf::from(home)
        .join("Library")
        .join("Mobile Documents")
        .join("com~apple~CloudDocs")
        .join("Journal")
        .join("AppleJournalEntries");
    if candidate.is_dir() {
        Some(candidate.to_string_lossy().into_owned())
    } else {
        None
    }
}
