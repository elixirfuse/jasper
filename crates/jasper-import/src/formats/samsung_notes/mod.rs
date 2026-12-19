//! Samsung Notes backup archives (port of the reference
//! `samsung-notes.ts` importer).
//!
//! A note ships as an `.sdocx` archive: a `note.note` record with the
//! typed text and metadata, `.page` records with the pen strokes, and a
//! `media/` folder. Picked `.sdocx` files import directly; picked `.zip`
//! backups are walked for the `.sdocx` files inside, each landing under
//! the folder path it has in the archive (an export doesn't record the
//! Samsung Notes folder a note lived in).
//!
//! Typed text converts to markdown (spans, headings, lists, tables, code
//! blocks, images); each drawn page exports as an `<note> - Ink.svg`
//! attachment embedded at the end of the note. Pages holding text boxes,
//! placed objects, or PDF backgrounds are counted and reported, not
//! decoded.

mod convert;
#[cfg(test)]
#[path = "dataloss_tests.rs"]
mod dataloss_tests;
mod drawing;
#[cfg(test)]
#[path = "hostile_tests.rs"]
mod hostile_tests;
pub(crate) mod parse;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use crate::zipio::ZipSource;

use convert::ConvertOptions;
use parse::SamsungNote;

/// Importer for Samsung Notes.
pub struct SamsungNotesImporter;

/// Whether a zip path is one the import skips: anything under
/// `__MACOSX/` or a path segment starting with a dot (macOS metadata).
fn hidden_zip_path(path: &str) -> bool {
    let mut rest = path;
    loop {
        if rest.starts_with("__MACOSX/") || rest.starts_with('.') {
            return true;
        }
        match rest.find('/') {
            Some(idx) => rest = &rest[idx + 1..],
            None => return false,
        }
    }
}

/// Per-run wiring shared by the import steps below.
struct SamsungRun<'a> {
    ctx: &'a ImportContext,
    base: &'a ImporterBase,
    duplicates: DuplicateHandling,
    vault: &'a dyn VaultWriter,
    folder: String,
    /// Vault-relative folder attachments land in (empty = vault root).
    attachments_folder: String,
}

/// One opened `.sdocx`: its parsed note, display title, and archive
/// entries by path relative to the note's root.
struct OpenedNote {
    note: SamsungNote,
    files: Vec<(String, SourceFile)>,
}

impl OpenedNote {
    /// The media archive entry for a bind ID, if the note lists it.
    fn media_entry(&self, bind_id: u32) -> Option<&SourceFile> {
        let filename = self.note.media.get(&bind_id)?;
        self.files
            .iter()
            .find(|(path, _)| path == &format!("media/{filename}"))
            .map(|(_, entry)| entry)
    }
}

impl FormatImporter for SamsungNotesImporter {
    fn id(&self) -> FormatId {
        FormatId::SamsungNotes
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["sdocx", "zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Samsung Notes"
    }

    fn description(&self) -> &'static str {
        "Samsung Notes backup archives (.sdocx notes and backup zips)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let base = ImporterBase::new(FormatId::SamsungNotes, opts);
        let folder = base.resolve_output_folder(vault, Self.default_output_folder())?;
        let attachments_folder = match opts.attachments_subfolder.as_deref() {
            Some(sub) if !sub.trim().is_empty() => util::sanitize_file_path(sub, ""),
            _ => String::new(),
        };
        if !attachments_folder.is_empty() {
            vault.create_folder(&attachments_folder)?;
        }

        let run = SamsungRun {
            ctx,
            base: &base,
            duplicates: opts.duplicates,
            vault,
            folder,
            attachments_folder,
        };

        for file in source.files() {
            if ctx.should_stop() {
                return Ok(());
            }
            match file.extension.as_str() {
                "sdocx" => run.import_note_file(file, &run.folder),
                "zip" => {
                    if let Err(err) = run.import_backup(file) {
                        ctx.report_failed_err(&file.fullpath, err);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}

impl SamsungRun<'_> {
    /// Import every `.sdocx` inside a picked backup zip, into the folder
    /// path it has in the archive.
    fn import_backup(&self, file: &SourceFile) -> Result<()> {
        let zip = ZipSource::from_source(file)?;
        let archive = zip.to_source_folder(&file.name)?;
        let container_prefix = format!("{}/", file.name);
        for entry in archive.files() {
            if self.ctx.should_stop() {
                return Ok(());
            }
            let Some(rel) = entry.fullpath.strip_prefix(&container_prefix) else {
                continue;
            };
            if entry.extension != "sdocx" || hidden_zip_path(rel) {
                continue;
            }
            let parent = crate::vault::parent_of(rel).unwrap_or_default();
            let subfolder = util::sanitize_file_path(&parent, "");
            let dest = if subfolder.is_empty() {
                self.folder.clone()
            } else {
                self.base
                    .ensure_folder(self.vault, &format!("{}/{subfolder}", self.folder))?
            };
            self.import_note_file(entry, &dest);
        }
        Ok(())
    }

    /// Import one `.sdocx` (or skip it); every failure is reported and
    /// keeps the run going.
    fn import_note_file(&self, file: &SourceFile, dest: &str) {
        let outcome = self.import_note(file, dest);
        if let Err(err) = outcome {
            self.ctx.report_failed_err(&file.fullpath, err);
        }
    }

    /// Open, convert, and write one note.
    fn import_note(&self, file: &SourceFile, dest: &str) -> Result<()> {
        let Some(opened) = self.open_note(file)? else {
            self.ctx
                .report_skipped(&file.fullpath, Some("not a Samsung Notes note".to_string()));
            return Ok(());
        };
        let note = &opened.note;

        let fallback_title = if note.title.is_empty() {
            file.basename.clone()
        } else {
            note.title.clone()
        };
        let sanitized = util::sanitize_file_name(&fallback_title, "");
        let mut vars = serde_json::Map::new();
        vars.insert(
            "title".into(),
            serde_json::Value::String(fallback_title.clone()),
        );
        let title = self.base.render_title(&sanitized, &vars);
        let times = FileTimes::from_millis(note.ctime, note.mtime);

        // Plan before writing attachments, so a note left alone gets none
        // and its drawings share its final name.
        let file_name = self.base.note_file_name(&title, dest);
        let desired = if dest.is_empty() {
            file_name.clone()
        } else {
            format!("{dest}/{file_name}")
        };
        // Skip only an earlier import's note. A path this run already
        // wrote belongs to a different, same-titled note; skipping it here
        // would hand `write_note` an empty body that it then writes as a
        // fresh ` 1.md` sibling.
        if self.duplicates == DuplicateHandling::Skip
            && self.vault.exists(&desired)
            && !self.base.has_claimed(&desired)
        {
            self.base.write_note(
                self.ctx,
                self.vault,
                dest,
                &title,
                "",
                NoteWrite {
                    source_id: None,
                    times,
                    template_variables: None,
                },
            )?;
            return Ok(());
        }
        let planned =
            if self.duplicates == DuplicateHandling::CreateCopy && self.vault.exists(&desired) {
                self.base.unique_path(self.vault, dest, &file_name)
            } else {
                desired.clone()
            };
        // Drawings and the note share the canonical name; versioned
        // re-import copies keep pointing at the same attachment name so
        // identical bytes reuse the existing file.
        let note_name = file_name
            .strip_suffix(".md")
            .unwrap_or(&file_name)
            .to_string();
        let _ = planned;

        let mut images: HashMap<u32, String> = HashMap::new();
        if let Some(body) = &note.body {
            for bind_id in parse::image_bind_ids(Some(body)) {
                if self.ctx.should_stop() {
                    return Ok(());
                }
                let Some(entry) = opened.media_entry(bind_id) else {
                    let name = note
                        .media
                        .get(&bind_id)
                        .cloned()
                        .unwrap_or_else(|| bind_id.to_string());
                    self.ctx.report_skipped(
                        name,
                        Some(format!("the image is missing from note {title:?}")),
                    );
                    continue;
                };
                match self.import_image(entry) {
                    Ok(Some(path)) => {
                        images.insert(bind_id, path);
                    }
                    Ok(None) => {}
                    Err(err) => self.ctx.report_failed_err(&entry.fullpath, err),
                }
            }
        }

        let mut drawings: Vec<Option<String>> = Vec::new();
        for strokes in &note.drawings {
            if self.ctx.should_stop() {
                return Ok(());
            }
            // One drawing failing to write is reported and left out, as
            // the reference does; `?` here lost the whole note's text.
            match self.import_drawing(&note_name, strokes) {
                Ok(path) => drawings.push(path),
                Err(err) => {
                    self.ctx
                        .report_failed_err(format!("{note_name} - Ink.svg"), err);
                    drawings.push(None);
                }
            }
        }

        let content = convert::convert_samsung_note(
            note,
            &ConvertOptions {
                embed_image: &|bind_id| images.get(&bind_id).map(|path| format!("![[{path}]]")),
                embed_drawing: &|index| {
                    drawings
                        .get(index)
                        .and_then(|path| path.clone())
                        .map(|path| format!("![[{path}]]"))
                },
            },
        );
        let outcome = self.base.write_note(
            self.ctx,
            self.vault,
            dest,
            &title,
            &content,
            NoteWrite {
                source_id: None,
                times,
                template_variables: None,
            },
        )?;
        if outcome.written() {
            self.ctx.report_note_success(&file.fullpath);
            if note.unsupported_pages > 0 {
                self.ctx.report_message(format!(
                    "{note_name} has pages that could not be read; they were left out"
                ));
            }
        }
        Ok(())
    }

    /// Read an `.sdocx` and parse its note. `Ok(None)` when the archive
    /// holds no `note.note` at all.
    fn open_note(&self, file: &SourceFile) -> Result<Option<OpenedNote>> {
        let zip = ZipSource::from_source(file)?;
        let archive = zip.to_source_folder(&file.name)?;
        let container_prefix = format!("{}/", file.name);
        let entries = archive.files();

        let note_entry = entries.iter().find(|entry| entry.name == "note.note");
        let Some(note_entry) = note_entry else {
            return Ok(None);
        };

        let note_rel = note_entry
            .fullpath
            .strip_prefix(&container_prefix)
            .unwrap_or(&note_entry.name);
        let root = match crate::vault::parent_of(note_rel) {
            Some(parent) => format!("{parent}/"),
            None => String::new(),
        };
        let mut files: Vec<(String, SourceFile)> = Vec::new();
        for entry in &entries {
            let rel = entry
                .fullpath
                .strip_prefix(&container_prefix)
                .unwrap_or(&entry.name);
            if !rel.starts_with(&root) || hidden_zip_path(rel) {
                continue;
            }
            files.push((rel[root.len()..].to_string(), (*entry).clone()));
        }

        const MAX_TOTAL_PAGE_BYTES: usize = 256 << 20;
        let mut total_page_bytes = 0usize;
        let mut pages: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        for (path, entry) in &files {
            if !path.contains('/') && entry.extension == "page" {
                let bytes = entry.read_bytes()?;
                total_page_bytes = total_page_bytes.saturating_add(bytes.len());
                if total_page_bytes > MAX_TOTAL_PAGE_BYTES {
                    return Err(ImportError::Archive(
                        "Samsung Notes .page entries exceed the 256 MiB per-note limit".into(),
                    ));
                }
                let name = path.strip_suffix(".page").unwrap_or(path);
                pages.insert(name.to_string(), bytes);
            }
        }
        let media_info = files
            .iter()
            .find(|(path, _)| path == "media/mediaInfo.dat")
            .map(|(_, entry)| entry.read_bytes())
            .transpose()?;
        let page_order = files
            .iter()
            .find(|(path, _)| path == "pageIdInfo.dat")
            .map(|(_, entry)| entry.read_bytes())
            .transpose()?;
        let note_bytes = note_entry.read_bytes()?;

        let note = match parse::parse_samsung_note(
            &note_bytes,
            media_info.as_deref(),
            page_order.as_deref(),
            &pages,
        ) {
            Ok(note) => note,
            Err(err) => return Err(ImportError::Other(err.to_string())),
        };

        Ok(Some(OpenedNote { note, files }))
    }

    /// Write one image attachment next to its note, deduplicating by
    /// content.
    fn import_image(&self, entry: &SourceFile) -> Result<Option<String>> {
        self.ctx.status(format!("Importing {}", entry.name));
        let data = entry.read_bytes()?;
        let name = parse::media_display_name(&entry.name);
        self.base.write_attachment(
            self.ctx,
            self.vault,
            &self.attachments_folder,
            &name,
            &data,
            entry.times(),
        )
    }

    /// Export one page's strokes as `<note> - Ink.svg`.
    fn import_drawing(
        &self,
        note_name: &str,
        strokes: &[parse::SamsungStroke],
    ) -> Result<Option<String>> {
        let name = format!("{note_name} - Ink.svg");
        let Some(svg) = drawing::drawing_to_svg(strokes) else {
            return Ok(None);
        };
        self.base.write_attachment(
            self.ctx,
            self.vault,
            &self.attachments_folder,
            &name,
            svg.as_bytes(),
            FileTimes::default(),
        )
    }
}
