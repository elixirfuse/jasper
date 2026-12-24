//! Tomboy Notes XML files (port of `tomboy.ts` around its `tomboy/core.ts`
//! conversion core).
//!
//! Each picked `.note` file is one note: the XML is parsed into a title, a
//! date-stamped note-content subtree, and system tags; the conversion core
//! renders markdown (todo-aware lists, wikilinks from internal links,
//! frontmatter with created/changed stamps and notebook tags); the note is
//! written under the output folder under its sanitized title, with the
//! note's own dates restored as file times.

mod core;
#[cfg(test)]
mod core_tests;
#[cfg(test)]
mod importer_tests;
mod xml;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::ImportOptions;
use crate::time::FileTimes;
use crate::vault::VaultWriter;

/// Importer for Tomboy Notes.
pub struct TomboyImporter;

/// Per-run settings read from `format_options["tomboy"]`.
#[derive(Debug, Clone)]
struct TomboyRunSettings {
    todo_enabled: bool,
    keep_title: core::KeepTitleMode,
}

impl TomboyRunSettings {
    fn from_options(opts: &ImportOptions) -> Self {
        let map = opts.options_for("tomboy");
        Self {
            todo_enabled: ImportOptions::bool_option(&map, "todo", true),
            keep_title: match ImportOptions::string_option(&map, "keepTitle").as_deref() {
                Some("yes") => core::KeepTitleMode::Yes,
                Some("no") => core::KeepTitleMode::No,
                _ => core::KeepTitleMode::Automatic,
            },
        }
    }
}

impl FormatImporter for TomboyImporter {
    fn id(&self) -> FormatId {
        FormatId::Tomboy
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["note"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Tomboy"
    }

    fn description(&self) -> &'static str {
        "Tomboy/Gnote notes (.note XML)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let files = source.files();
        if files.is_empty() {
            ctx.report_message("pick at least one file to import");
            return Ok(());
        }

        let save_ids =
            ImportOptions::bool_option(&opts.options_for("tomboy"), "saveSourceId", true);
        let base = ImporterBase::new(FormatId::Tomboy, opts).with_source_ids("tomboy-id", save_ids);
        let folder = base.resolve_output_folder(vault, self.default_output_folder())?;
        let settings = TomboyRunSettings::from_options(opts);

        ctx.report_progress(0, files.len() as u64);
        for (index, file) in files.iter().enumerate() {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Importing {}", file.name));

            if file.extension != "note" {
                ctx.report_skipped(&file.fullpath, Some("not a Tomboy .note file".into()));
                ctx.report_progress(index as u64 + 1, files.len() as u64);
                continue;
            }

            match self.import_one(ctx, vault, &base, &folder, &settings, file) {
                Ok(()) => {}
                Err(err) => ctx.report_failed_err(&file.fullpath, err),
            }
            ctx.report_progress(index as u64 + 1, files.len() as u64);
        }
        Ok(())
    }
}

impl TomboyImporter {
    fn import_one(
        &self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        base: &ImporterBase,
        folder: &str,
        settings: &TomboyRunSettings,
        file: &crate::model::SourceFile,
    ) -> Result<()> {
        let xml_content = file.read_text()?;

        let converter_settings = core::TomboySettings {
            todo_enabled: settings.todo_enabled,
            keep_title: settings.keep_title,
        };
        let note = core::parse_tomboy_note(&xml_content).map_err(|err| {
            crate::error::ImportError::invalid_data(format!("malformed .note XML: {err}"))
        })?;
        let mut converter = core::TomboyCoreConverter::new(converter_settings).in_folder(folder);
        let markdown = converter.convert_to_markdown(&note);

        let outcome = base.write_note(
            ctx,
            vault,
            folder,
            &note.title,
            &markdown,
            NoteWrite {
                // The reference's id: the note file's GUID name.
                source_id: Some(file.basename.clone()),
                times: FileTimes {
                    created_ms: note.created_ms,
                    modified_ms: note.changed_ms,
                },
                template_variables: None,
            },
        )?;
        if outcome.written() {
            ctx.report_note_success(&file.fullpath);
        }
        Ok(())
    }
}
