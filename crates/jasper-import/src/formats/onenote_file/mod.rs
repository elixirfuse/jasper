//! OneNote local exports (`.onepkg2`/`.onepkg`/`.one` cabinets and unpacked
//! backup folders): Cabinet + LZX decompression, OneStore binary parsing,
//! the semantic layer resolving pages, and page conversion to markdown
//! notes in a jasper vault (port of the reference `onenote-file/`
//! importer).

pub(crate) mod backup_folder;
pub(crate) mod cabinet;
pub(crate) mod convert;
pub(crate) mod errors;
pub(crate) mod ink_svg;
pub(crate) mod lzx;
pub(crate) mod nfkc;
pub(crate) mod onestore;
pub(crate) mod onex;
pub(crate) mod package;
pub(crate) mod semantic;

#[cfg(test)]
mod tests;

#[cfg(test)]
#[path = "hostile_tests.rs"]
mod hostile_tests;

#[cfg(test)]
#[path = "dataloss_tests.rs"]
mod dataloss_tests;

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::base::{ImporterBase, NoteOutcome, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::{base_name, VaultWriter};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use cabinet::CabinetLimits;
use errors::{OneNoteError, OneNoteErrorKind};
use onestore::options::ReaderOptions;
use semantic::content::Page;

/// Importer for OneNote local exports.
pub struct OneNoteFileImporter;

impl FormatImporter for OneNoteFileImporter {
    fn id(&self) -> FormatId {
        FormatId::OneNoteFile
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["onepkg2", "onepkg", "one", "onex"]
    }

    fn default_output_folder(&self) -> &'static str {
        "OneNote"
    }

    fn description(&self) -> &'static str {
        "Local OneNote exports and backups."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let base = ImporterBase::new(FormatId::OneNoteFile, opts)
            .with_source_ids(crate::formats::onenote::ONENOTE_ID_PROPERTY, true);
        let folder = base.resolve_output_folder(vault, Self.default_output_folder())?;
        let reader_options = ReaderOptions::default();
        let limits = CabinetLimits::default();

        // Sections come from picked packages and bare `.one` files, plus
        // whatever a picked folder holds. A OneNote backup folder keeps one
        // subfolder per version (`1.0/`, `2.0/`, ...); only the version
        // `find_backup_folder` selects is read, or every older copy of a
        // section would be imported beside the newest.
        let is_section_file = |file: &SourceFile| {
            matches!(
                file.extension.as_str(),
                "onepkg2" | "onepkg" | "one" | "onex"
            )
        };
        let mut picked: Vec<&SourceFile> = Vec::new();
        let mut claimed: HashSet<String> = HashSet::new();
        for entry in &source.entries {
            let candidates: Vec<&SourceFile> = match entry {
                SourceEntry::File(file) => vec![file],
                SourceEntry::Folder(top_folder) => {
                    let backup = backup_folder::find_backup_folder(top_folder);
                    if std::ptr::eq(backup, top_folder) {
                        top_folder.files()
                    } else {
                        backup
                            .files()
                            .into_iter()
                            .filter(|file| file.extension == "one")
                            .collect()
                    }
                }
            };
            for file in candidates {
                if is_section_file(file) && claimed.insert(file.fullpath.clone()) {
                    picked.push(file);
                }
            }
        }

        let run = OneNoteRun {
            ctx,
            base: &base,
            vault,
            duplicates: opts.duplicates,
            reader_options: &reader_options,
            limits: &limits,
            picked: &picked,
            out_folder: &folder,
            all_names: OnceCell::new(),
        };
        for file in &picked {
            if ctx.should_stop() {
                return Ok(());
            }
            match run.import_file(file) {
                Ok(()) => {}
                Err(err) => run.report_error(&file.fullpath, err),
            }
        }
        Ok(())
    }
}

/// How one file-level failure is classified for reporting.
enum OneNoteRunError {
    /// A container/store failure with a stable OneNote code.
    Format(OneNoteError),
    /// A vault write failed.
    Vault(ImportError),
}

impl From<OneNoteError> for OneNoteRunError {
    fn from(err: OneNoteError) -> Self {
        OneNoteRunError::Format(err)
    }
}

impl From<ImportError> for OneNoteRunError {
    fn from(err: ImportError) -> Self {
        OneNoteRunError::Vault(err)
    }
}

/// Per-run wiring shared by the import steps below.
struct OneNoteRun<'a> {
    ctx: &'a ImportContext,
    base: &'a ImporterBase,
    vault: &'a dyn VaultWriter,
    duplicates: DuplicateHandling,
    reader_options: &'a ReaderOptions,
    limits: &'a CabinetLimits,
    /// Every file of the run and the folder its sections land in.
    picked: &'a [&'a SourceFile],
    out_folder: &'a str,
    /// See [`OneNoteRun::name_in_any_section`].
    all_names: OnceCell<HashMap<String, String>>,
}

impl OneNoteRun<'_> {
    /// A whole source file failing is reported per the reference shell:
    /// rights-protected and unsupported shapes are skips, everything else
    /// is a failure.
    fn report_error(&self, name: &str, err: OneNoteRunError) {
        match err {
            OneNoteRunError::Format(format_err) => {
                let reason = format_err.to_string();
                if matches!(
                    format_err.kind,
                    OneNoteErrorKind::Protected | OneNoteErrorKind::Unsupported
                ) {
                    self.ctx.report_skipped(name, Some(reason));
                } else {
                    self.ctx.report_failed(name, Some(reason));
                }
            }
            OneNoteRunError::Vault(vault_err) => {
                self.ctx.report_failed_err(name, vault_err);
            }
        }
    }

    /// Opens one picked file and imports every section it holds.
    fn import_file(&self, file: &SourceFile) -> std::result::Result<(), OneNoteRunError> {
        let data = file.read_bytes()?;
        let entries = package::read_sections(&data, &file.name, None, self.limits)?;

        for entry in &entries {
            if self.ctx.should_stop() {
                return Ok(());
            }
            let section = match entry.read(self.reader_options) {
                Ok(section) => section,
                Err(err) => {
                    self.report_error(&entry.title, OneNoteRunError::Format(err));
                    continue;
                }
            };
            self.import_section(&section, &entry.title, self.out_folder, &entry.groups)?;
        }
        Ok(())
    }

    /// The folder of one section. Its groups become folders, as OneNote shows
    /// them.
    fn section_path(
        section: &semantic::content::Section,
        fallback_name: &str,
        out_folder: &str,
        groups: &[String],
    ) -> String {
        let section_name = if section.name.is_empty() {
            fallback_name
        } else {
            &section.name
        };
        let mut path = out_folder.to_string();
        for part in groups.iter().map(String::as_str).chain([section_name]) {
            if !path.is_empty() {
                path.push('/');
            }
            path.push_str(&util::sanitize_file_name(part, ""));
        }
        path
    }

    /// Imports one section: its pages nest by level, and every page failure
    /// is reported without stopping.
    fn import_section(
        &self,
        section: &semantic::content::Section,
        fallback_name: &str,
        out_folder: &str,
        groups: &[String],
    ) -> std::result::Result<(), OneNoteRunError> {
        let section_folder = self.base.ensure_folder(
            self.vault,
            &Self::section_path(section, fallback_name, out_folder, groups),
        )?;

        let names = self.planned_names(&section.pages, &section_folder);

        // A page folder is created only when its first subpage arrives.
        enum Level {
            Folder(String),
            Path(String),
        }
        let mut levels: Vec<Level> = vec![Level::Folder(section_folder.clone())];
        let mut done: u64 = 0;

        for page in &section.pages {
            if self.ctx.should_stop() {
                return Ok(());
            }
            if page.is_deleted {
                continue;
            }

            done += 1;
            self.ctx.report_progress(done, section.pages.len() as u64);

            let depth = (page.level as usize).min(levels.len() - 1);
            levels.truncate(depth + 1);

            let target = match &levels[depth] {
                Level::Folder(path) => path.clone(),
                Level::Path(path) => path.clone(),
            };
            if matches!(levels[depth], Level::Path(_)) {
                self.base.ensure_folder(self.vault, &target)?;
                levels[depth] = Level::Folder(target.clone());
            }

            let written = self.import_page(page, &target, &names);

            levels.push(match written {
                Some(name) => Level::Path(format!("{target}/{name}")),
                None => Level::Folder(target),
            });
        }
        Ok(())
    }

    /// The note name of every page in a section, by its sanitized title.
    /// Windows limits the whole path, so where a long title is cut depends on
    /// the folder the page lands in, and a link knows only the title. Follows
    /// the levels as [`Self::import_section`] does; the first of several pages
    /// with one title is the one that keeps the name.
    fn planned_names(&self, pages: &[Page], section_folder: &str) -> HashMap<String, String> {
        let mut names = HashMap::new();
        let mut folders = vec![section_folder.to_string()];
        for page in pages.iter().filter(|page| !page.is_deleted) {
            folders.truncate((page.level as usize).min(folders.len() - 1) + 1);
            let folder = &folders[folders.len() - 1];
            let title = util::sanitize_file_name(&page.title, "");
            let file_name = self.base.note_file_name(&title, folder);
            let name = file_name.strip_suffix(".md").unwrap_or(&file_name);
            let own_folder = format!("{folder}/{name}");
            names.entry(title).or_insert_with(|| name.to_string());
            folders.push(own_folder);
        }
        names
    }

    fn add_names(
        &self,
        all: &mut HashMap<String, String>,
        section: &semantic::content::Section,
        fallback_name: &str,
        groups: &[String],
    ) {
        let folder = Self::section_path(section, fallback_name, self.out_folder, groups);
        for (title, name) in self.planned_names(&section.pages, &folder) {
            all.entry(title).or_insert(name);
        }
    }

    /// The note name of a page in any section of the run. Sections are read
    /// one at a time, and the one a link points to may come later or sit in
    /// another file, so the first link that needs this reads them all once
    /// more. Files that cannot be read are reported by the import itself.
    fn name_in_any_section(&self, title: &str) -> Option<String> {
        let all = self.all_names.get_or_init(|| {
            let mut all = HashMap::new();
            for file in self.picked {
                let Ok(data) = file.read_bytes() else {
                    continue;
                };
                let Ok(entries) = package::read_sections(&data, &file.name, None, self.limits)
                else {
                    continue;
                };
                for entry in &entries {
                    if self.ctx.should_stop() {
                        return all;
                    }
                    let Ok(section) = entry.read(self.reader_options) else {
                        continue;
                    };
                    self.add_names(&mut all, &section, &entry.title, &entry.groups);
                }
            }
            all
        });
        all.get(title).cloned()
    }

    /// Converts and writes one page; failures are reported and keep the
    /// run going. Returns the note's name (without `.md`) when one exists
    /// at the destination, so subpages nest in a folder of that name.
    fn import_page(
        &self,
        page: &Page,
        target: &str,
        names: &HashMap<String, String>,
    ) -> Option<String> {
        let title = util::sanitize_file_name(&page.title, "");
        let times = FileTimes::from_millis(page.created_utc, page.last_modified_utc);
        let file_name = self.base.note_file_name(&title, target);
        let desired = if target.is_empty() {
            file_name
        } else {
            format!("{target}/{file_name}")
        };

        // Preflight so a skipped note writes no attachments.
        if self.duplicates == DuplicateHandling::Skip
            && self
                .base
                .previously_imported(self.vault, &desired, Some(&page.id))
                .is_some()
        {
            return match self.base.write_note(
                self.ctx,
                self.vault,
                target,
                &title,
                "",
                NoteWrite {
                    source_id: Some(page.id.clone()),
                    times,
                    template_variables: None,
                },
            ) {
                Ok(outcome) => Some(note_stem(&outcome)),
                Err(err) => {
                    self.ctx.report_failed_err(&title, err);
                    None
                }
            };
        }

        // Attachments live in an `attachments` folder next to the note.
        let attachments_dir = if target.is_empty() {
            "attachments".to_string()
        } else {
            format!("{target}/attachments")
        };

        match self.convert_and_write(page, target, &title, &attachments_dir, times, names) {
            Ok(outcome) => {
                if outcome.written() {
                    self.ctx.report_note_success(&title);
                }
                Some(note_stem(&outcome))
            }
            Err(err) => {
                self.ctx.report_failed_err(&title, err);
                None
            }
        }
    }

    /// Runs the conversion with vault-backed asset saving, then writes the
    /// note with its frontmatter.
    fn convert_and_write(
        &self,
        page: &Page,
        target: &str,
        title: &str,
        attachments_dir: &str,
        times: FileTimes,
        names: &HashMap<String, String>,
    ) -> Result<NoteOutcome> {
        let attachments_dir = attachments_dir.to_string();
        let note_folder = target.to_string();
        let vault = self.vault;
        let ctx = self.ctx;
        let base = self.base;

        let mut save_attachment =
            |bytes: &[u8], suggested: &str| -> Option<convert::ResolvedAttachment> {
                let mut suggested = suggested.to_string();
                if util::extension_from_name(&suggested).is_none() {
                    if let Some(sniffed) = util::extension_from_bytes(bytes) {
                        suggested = format!("{suggested}.{sniffed}");
                    }
                }
                // Through the run's shared attachment writer: every page
                // of a section shares this folder, and a per-page set of
                // taken names let one page's attachment (or a file already
                // in the vault) be overwritten by another's.
                let path = match base.write_attachment(
                    ctx,
                    vault,
                    &attachments_dir,
                    &suggested,
                    bytes,
                    FileTimes::default(),
                ) {
                    Ok(Some(path)) => path,
                    Ok(None) => return None,
                    Err(err) => {
                        ctx.report_failed_err(&suggested, err);
                        return None;
                    }
                };
                let clean = base_name(&path).to_string();
                // The markdown links the attachment relative to the note.
                let prefix = if note_folder.is_empty() {
                    String::new()
                } else {
                    format!("{note_folder}/")
                };
                let link_path = path.strip_prefix(&prefix).unwrap_or(&path).to_string();
                Some(convert::ResolvedAttachment {
                    path: link_path,
                    name: clean,
                })
            };
        let resolve_internal_link = |page_title: &str| {
            let title = util::sanitize_file_name(page_title, "");
            if let Some(name) = names.get(&title) {
                return name.clone();
            }
            // Another section's page. Only a long title can have been cut.
            let elsewhere = util::name_depends_on_folder(&title)
                .then(|| self.name_in_any_section(&title))
                .flatten();
            elsewhere.unwrap_or(title)
        };
        let mut on_skipped = |name: &str, reason: &str| {
            self.ctx.report_skipped(name, Some(reason.to_string()));
        };

        let mut options = convert::ConvertOptions {
            save_attachment: &mut save_attachment,
            resolve_internal_link: Some(&resolve_internal_link),
            on_skipped: Some(&mut on_skipped),
            note_name: Some(title.to_string()),
            is_cancelled: Some(&|| self.ctx.is_cancelled()),
        };
        let converted = convert::convert_page(page, &mut options);

        let content = format!("{}{}", frontmatter(page), converted.markdown);
        self.base.write_note(
            self.ctx,
            self.vault,
            target,
            title,
            &content,
            NoteWrite {
                source_id: Some(page.id.clone()),
                times,
                template_variables: None,
            },
        )
    }
}

/// The name of the note an outcome landed on, without `.md`.
fn note_stem(outcome: &NoteOutcome) -> String {
    let name = base_name(outcome.path());
    name.strip_suffix(".md").unwrap_or(name).to_string()
}

/// The note frontmatter: title, level, and the page's times.
fn frontmatter(page: &Page) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!(
        "title: {}\n",
        serde_json::to_string(&page.title).unwrap_or_else(|_| "\"\"".to_string())
    ));
    out.push_str(&format!("level: {}\n", page.level));
    if let Some(created) = page.created_utc {
        out.push_str(&format!("created: {}\n", iso8601_strict(created)));
    }
    if let Some(updated) = page.last_modified_utc {
        out.push_str(&format!("updated: {}\n", iso8601_strict(updated)));
    }
    out.push_str("---\n");
    out
}

/// `Date.toISOString` always carries three fraction digits.
fn iso8601_strict(ms: i64) -> String {
    let base = crate::time::iso8601_from_unix_ms(ms);
    if base.contains('.') {
        base
    } else {
        // `...Z` -> `...000Z`
        let without_z = base.trim_end_matches('Z');
        format!("{without_z}.000Z")
    }
}
