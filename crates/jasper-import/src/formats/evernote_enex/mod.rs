//! Evernote ENEX exports (`.enex`): one XML file of `<note>` elements per
//! notebook, each note becoming a markdown note in the jasper vault.
//!
//! The run mirrors the reference importer: every picked `.enex` file is a
//! notebook (its basename after the `@@@` stack separator; stack segments
//! become nested folders). Notes are parsed with the bounded XML reader in
//! [`xml`], planned first (title and destination, so links between notes
//! resolve to their post-import names), then converted — resources are
//! written as attachments and deduplicated by their MD5 hash, the XHTML
//! body converts through the shared HTML-to-Markdown engine (which handles
//! `en-note`, `en-media`, `en-todo`, `en-crypt`, and style-driven code
//! blocks), v10 task lists land where their group markers sit, and
//! frontmatter carries tags, the source URL, author, location, reminder,
//! and the note's dates. A final pass resolves the internal note links
//! into wikilinks; links no note answers to are reported.
//!
//! Per-note failures are non-fatal and logged; cancellation is polled at
//! file and note boundaries.

#[cfg(test)]
mod importer_tests;
mod links;
mod md5;
mod metadata;
mod model;
mod tasks;
mod xml;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::ImporterBase;
use crate::formats::{FormatId, FormatImporter};
use crate::html_to_md::{html_to_markdown_with_options, HtmlToMarkdownOptions};
use crate::model::{SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::VaultWriter;
use links::{apply_links, prepare_content, PreparedLink};
use model::{note_from_element, EnexNote, EnexResource};
use std::collections::{HashMap, HashSet};

/// Importer for Evernote ENEX exports.
pub struct EvernoteEnexImporter;

impl FormatImporter for EvernoteEnexImporter {
    fn id(&self) -> FormatId {
        FormatId::EvernoteEnex
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["enex"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Evernote"
    }

    fn description(&self) -> &'static str {
        "Evernote ENEX exports."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let mut run = EnexRun::new(ctx, opts, vault)?;
        run.run(source);
        Ok(())
    }
}

/// One converted note awaiting link resolution and the final write.
struct NoteDraft {
    /// The planning title (`Untitled` when the note had none).
    title: String,
    /// Planned vault-relative path (with `.md`).
    path: String,
    /// Planned onto an existing note under duplicate `Skip`; links still
    /// resolve to it but nothing is written.
    skip_write: bool,
    /// Converted markdown, with link tokens and frontmatter.
    markdown: String,
    times: FileTimes,
    links: Vec<PreparedLink>,
    /// This note's notebook name (link fallback naming).
    notebook: String,
}

/// The whole import run.
struct EnexRun<'a> {
    ctx: &'a ImportContext,
    base: ImporterBase,
    vault: &'a dyn VaultWriter,
    folder: String,
    duplicates: DuplicateHandling,
    settings: RunSettings,
    /// Sanitized note title -> planned path (`None` = ambiguous title).
    planned: HashMap<String, Option<String>>,
    drafts: Vec<NoteDraft>,
    /// Paths of `drafts`, so planning a note is a set lookup rather than
    /// a scan of every earlier draft per candidate name.
    draft_paths: HashSet<String>,
    /// Desired path -> first sibling suffix not yet known to be taken.
    /// Taken names only accumulate during a run, so the next search for
    /// the same name resumes here instead of retrying ` 1`, ` 2`... (that
    /// retry made thousands of `Untitled` notes plan in cubic time).
    next_suffix: HashMap<String, u32>,
}

use metadata::RunSettings;

impl<'a> EnexRun<'a> {
    fn new(
        ctx: &'a ImportContext,
        opts: &ImportOptions,
        vault: &'a dyn VaultWriter,
    ) -> Result<Self> {
        let base = ImporterBase::new(FormatId::EvernoteEnex, opts);
        let folder =
            base.resolve_output_folder(vault, EvernoteEnexImporter.default_output_folder())?;
        Ok(Self {
            ctx,
            base,
            vault,
            folder,
            duplicates: opts.duplicates,
            settings: metadata::RunSettings::from_options(opts),
            planned: HashMap::new(),
            drafts: Vec::new(),
            draft_paths: HashSet::new(),
            next_suffix: HashMap::new(),
        })
    }

    fn run(&mut self, source: &SourceRoot) {
        let files: Vec<&SourceFile> = source
            .files()
            .into_iter()
            .filter(|file| file.extension == "enex")
            .collect();
        if files.is_empty() {
            self.ctx
                .report_message("pick at least one .enex file to import");
            return;
        }

        let total = files.len() as u64;
        self.ctx.report_progress(0, total);
        for (index, file) in files.iter().enumerate() {
            if self.ctx.should_stop() {
                break;
            }
            self.ctx.status(format!("Importing {}", file.name));
            if let Err(err) = self.import_file(file) {
                self.ctx.report_failed_err(&file.fullpath, err);
            }
            self.ctx.report_progress(index as u64 + 1, total);
        }

        // Resolve links after every notebook has been planned, then write
        // every note that was converted before cancellation.
        let unresolved = self.resolve_links();
        if unresolved > 0 {
            if unresolved == 1 {
                self.ctx
                    .report_message("1 link could not be matched to a note.");
            } else {
                self.ctx.report_message(format!(
                    "{unresolved} links could not be matched to a note."
                ));
            }
        }
        self.write_drafts();
    }

    /// Parse one `.enex` file and draft every note it holds. Notes are
    /// converted as the parser emits them (the reference streams with
    /// sax), so the file's parsed notes and their base64 resources are
    /// never all held at once. A parse error after some notes keeps the
    /// ones already drafted and reports the file failed.
    fn import_file(&mut self, file: &SourceFile) -> Result<()> {
        let text = file.read_text()?;

        let (stack, notebook) = metadata::notebook_stack_and_name(&file.basename);
        let mut parent = self.folder.clone();
        for segment in &stack {
            let name = util::sanitize_file_name(segment, &parent);
            parent = metadata::join_path(&parent, &name);
            self.vault.create_folder(&parent)?;
        }
        let parent = self.plan_notebook_folder(&parent, &notebook)?;
        let attachments_folder = format!("{parent}/attachments");
        self.vault.create_folder(&attachments_folder)?;

        xml::for_each_wanted(&text, &["note"], |element| {
            if self.ctx.should_stop() {
                return false;
            }
            self.import_note(&element, file, &parent, &attachments_folder, &notebook);
            true
        })
        .map_err(|err| {
            crate::error::ImportError::invalid_data(format!("malformed ENEX XML: {err}"))
        })
    }

    /// Draft one parsed `<note>`; failures are reported, never fatal.
    fn import_note(
        &mut self,
        element: &xml::Element,
        file: &SourceFile,
        parent: &str,
        attachments_folder: &str,
        notebook: &str,
    ) {
        let note = match note_from_element(element) {
            Ok(note) => note,
            Err(err) => {
                self.ctx.report_failed(&file.fullpath, Some(err));
                return;
            }
        };
        if self.settings.skip_webclips && note.is_webclip {
            self.ctx
                .report_skipped(&note.title, Some("web clipper note".into()));
            return;
        }
        if let Err(err) = self.process_note(&note, parent, attachments_folder, notebook) {
            let report_as = if note.title.is_empty() {
                file.fullpath.clone()
            } else {
                note.title.clone()
            };
            self.ctx.report_failed_err(&report_as, err);
        }
    }

    /// Resolve (or claim) the vault folder a notebook's notes land in.
    /// `CreateCopy` gives a taken notebook a fresh sibling name; other
    /// modes reuse the existing folder.
    fn plan_notebook_folder(&mut self, prefix: &str, notebook: &str) -> Result<String> {
        let name = util::sanitize_file_name(notebook, prefix);
        let desired = metadata::join_path(prefix, &name);
        let free = if self.duplicates == DuplicateHandling::CreateCopy
            && self.base.is_taken(self.vault, &desired)
        {
            let base = &self.base;
            let folder = prefix.to_string();
            let candidate = util::available_file_name(&name, |candidate| {
                base.is_taken(self.vault, &metadata::join_path(&folder, candidate))
            });
            metadata::join_path(prefix, &candidate)
        } else {
            desired.clone()
        };
        self.base.claim(&free);
        self.vault.create_folder(&free)?;
        Ok(free)
    }

    /// Convert one note: resources, body, tasks, frontmatter.
    fn process_note(
        &mut self,
        note: &EnexNote,
        parent: &str,
        attachments_folder: &str,
        notebook: &str,
    ) -> Result<()> {
        let times = FileTimes {
            created_ms: note.created_ms,
            // A note never edited was last changed when it was created.
            modified_ms: note.updated_ms.or(note.created_ms),
        };

        // Plan first, so links in any note resolve to final names.
        let title = if note.title.trim().is_empty() {
            "Untitled".to_string()
        } else {
            note.title.trim().to_string()
        };
        let (planned_path, skip_write) = self.plan_note(&title, parent);
        // Links resolve by title; a repeated title is ambiguous and no
        // link may single one out.
        let title_key = util::sanitize_file_name(&note.title, parent);
        let planned_value = if self.planned.contains_key(&title_key) {
            None
        } else {
            Some(planned_path.clone())
        };
        self.planned.insert(title_key, planned_value);

        // Resources first: the converter maps media hashes to their
        // written paths.
        let mut media: HashMap<String, String> = HashMap::new();
        for resource in &note.resources {
            if let Some((hash, path)) = self.write_resource(resource, &times, attachments_folder) {
                media.entry(hash).or_insert(path);
            }
        }
        let mut content = note.content.clone();
        content = self.extract_data_url_resources(&content, attachments_folder, times);

        let (prepared, links) = prepare_content(&content);
        let converter_options = HtmlToMarkdownOptions::default()
            .with_media_mapper(move |hash: &str, _mime: &str| media.get(hash).cloned());
        let body = html_to_markdown_with_options(&prepared, &converter_options);
        let body = tasks::place_tasks(&body, &note.tasks, &self.settings.task_tag);

        let markdown = format!(
            "{}{}\n",
            util::serialize_front_matter(&metadata::frontmatter(note, &self.settings)),
            body
        );

        self.draft_paths.insert(planned_path.clone());
        self.drafts.push(NoteDraft {
            title,
            path: planned_path,
            skip_write,
            markdown,
            times,
            links,
            notebook: notebook.to_string(),
        });
        Ok(())
    }

    /// Reserve the destination for one note under the run's duplicate
    /// handling, returning the planned path and whether writing is
    /// skipped. The derivation mirrors what actually lands: planned paths
    /// are written directly in the write phase.
    fn plan_note(&mut self, title: &str, parent: &str) -> (String, bool) {
        let file_name = self.base.note_file_name(title, parent);
        let desired = metadata::join_path(parent, &file_name);
        let start = self.next_suffix.get(&desired).copied().unwrap_or(1);
        let taken = |candidate: &str| -> bool {
            self.draft_paths.contains(candidate) || self.base.is_taken(self.vault, candidate)
        };

        let (planned, next) = match self.duplicates {
            DuplicateHandling::Skip => {
                if taken(&desired) {
                    ((desired.clone(), true), None)
                } else {
                    ((desired.clone(), false), None)
                }
            }
            DuplicateHandling::Update => {
                // Overwrite the existing note; a second draft with the
                // same destination gets its own sibling.
                if self.draft_paths.contains(&desired) {
                    let (path, next) = metadata::next_free(parent, &desired, start, &taken);
                    ((path, false), Some(next))
                } else {
                    ((desired.clone(), false), None)
                }
            }
            DuplicateHandling::CreateCopy => {
                if taken(&desired) {
                    let (path, next) = metadata::next_free(parent, &desired, start, &taken);
                    ((path, false), Some(next))
                } else {
                    ((desired.clone(), false), None)
                }
            }
        };
        if let Some(next) = next {
            self.next_suffix.insert(desired, next);
        }
        planned
    }

    /// Write one resource (base64 payload) to the attachments folder,
    /// returning `(hash key, vault path)`. `None` when the payload is
    /// missing or undecodable (reported, non-fatal). Identical payloads
    /// within one note are written once: media elements reference them
    /// by their shared MD5.
    fn write_resource(
        &mut self,
        resource: &EnexResource,
        note_times: &FileTimes,
        attachments_folder: &str,
    ) -> Option<(String, String)> {
        let report_as = resource.file_name_attr.as_deref().unwrap_or("resource");
        if resource.data_text.trim().is_empty() {
            self.ctx
                .report_skipped(report_as, Some("resource data is missing or empty".into()));
            return None;
        }
        let bytes = match md5::decode_base64(&resource.data_text) {
            Some(bytes) => bytes,
            None => {
                self.ctx
                    .report_skipped(report_as, Some("resource data is not valid base64".into()));
                return None;
            }
        };
        // Media elements reference the resource by its MD5, unless the
        // export's recognition blob carries an explicit hash.
        let hash = model::recognition_hash(&resource.recognition_text)
            .unwrap_or_else(|| md5::md5_hex(&bytes));
        let file_name = model::resource_file_name(resource);
        let stamp = resource
            .timestamp_text
            .as_deref()
            .and_then(model::parse_datetime);
        let times = FileTimes {
            created_ms: stamp.or(note_times.created_ms),
            modified_ms: stamp.or(note_times.modified_ms),
        };
        let path = self.place_attachment(attachments_folder, &file_name, &bytes, times)?;
        Some((hash, path))
    }

    /// Place one attachment per the run's duplicate handling. Unlike the
    /// generic writer, `CreateCopy` never reuses a taken name: every
    /// resource gets its own sibling, matching the reference recordings.
    fn place_attachment(
        &mut self,
        folder: &str,
        name: &str,
        bytes: &[u8],
        times: FileTimes,
    ) -> Option<String> {
        let clean = util::sanitize_file_name(name, folder);
        let desired = metadata::join_path(folder, &clean);
        match self.duplicates {
            DuplicateHandling::CreateCopy => {
                let free = self.base.unique_path(self.vault, folder, &clean);
                let final_name = crate::vault::base_name(&free).to_string();
                self.write_attachment_reported(folder, &final_name, bytes, times)
            }
            DuplicateHandling::Skip => {
                if self.vault.exists(&desired) {
                    // Reuse an identical file; a different one gets a
                    // sibling (the reference's verdicts).
                    if self
                        .vault
                        .read_file(&desired)
                        .map(|old| old == bytes)
                        .unwrap_or(false)
                    {
                        return Some(desired);
                    }
                    let free = self.base.unique_path(self.vault, folder, &clean);
                    let final_name = crate::vault::base_name(&free).to_string();
                    self.write_attachment_reported(folder, &final_name, bytes, times)
                } else {
                    self.write_attachment_reported(folder, &clean, bytes, times)
                }
            }
            DuplicateHandling::Update => {
                self.write_attachment_reported(folder, &clean, bytes, times)
            }
        }
    }

    /// Write one attachment, reporting a failed write against its file
    /// name (as the reference's `commitResources` does) instead of
    /// dropping it silently; the note still imports without it.
    fn write_attachment_reported(
        &mut self,
        folder: &str,
        name: &str,
        bytes: &[u8],
        times: FileTimes,
    ) -> Option<String> {
        match self
            .base
            .write_attachment(self.ctx, self.vault, folder, name, bytes, times)
        {
            Ok(path) => path,
            Err(err) => {
                self.ctx.report_failed_err(name, err);
                None
            }
        }
    }

    /// Rewrite `src="data:..."` images into written attachments.
    fn extract_data_url_resources(
        &mut self,
        content: &str,
        attachments_folder: &str,
        times: FileTimes,
    ) -> String {
        if !content.contains("src=\"data:") {
            return content.to_string();
        }
        let mut out = String::with_capacity(content.len());
        let mut cursor = 0usize;
        let mut search = 0usize;
        while let Some(at) = content[search..].find("src=\"data:").map(|at| at + search) {
            let value_start = at + "src=\"".len();
            let Some(value_end) = content[value_start..].find('"').map(|at| at + value_start)
            else {
                break;
            };
            let value = &content[value_start..value_end];
            search = value_start + value.len() + 1;
            let Some((mime, base64, payload)) = metadata::parse_data_url(value) else {
                continue;
            };
            let decoded = if base64 {
                md5::decode_base64(payload)
            } else {
                metadata::percent_decode(payload).map(|text| text.into_bytes())
            };
            let Some(bytes) = decoded else {
                continue;
            };
            let ext = crate::mime::extension_for_mime(&mime);
            let name = if ext.is_empty() {
                "embedded.dat".to_string()
            } else {
                format!("embedded.{ext}")
            };
            if let Some(path) = self.place_attachment(attachments_folder, &name, &bytes, times) {
                out.push_str(&content[cursor..at]);
                out.push_str("src=\"");
                out.push_str(&path);
                out.push('"');
                cursor = value_end + 1;
            }
        }
        out.push_str(&content[cursor.min(content.len())..]);
        out
    }

    /// Replace link tokens in every draft with their resolved wikilinks,
    /// returning the count of links no note answered to.
    fn resolve_links(&mut self) -> usize {
        let planned = self.planned.clone();
        let mut unresolved = 0usize;
        for draft in &mut self.drafts {
            let from = crate::vault::parent_of(&draft.path).unwrap_or_default();
            let (body, missed) = apply_links(
                &draft.markdown,
                &draft.links,
                &from,
                &planned,
                &draft.notebook,
            );
            unresolved += missed;
            draft.markdown = body;
        }
        unresolved
    }

    /// Write every drafted note at its planned path. Notes planned onto
    /// existing content under `Skip` are reported, not written.
    fn write_drafts(&mut self) {
        for draft in std::mem::take(&mut self.drafts) {
            if draft.skip_write {
                self.ctx
                    .report_skipped(&draft.title, Some("already in vault".into()));
                continue;
            }
            let content = self.base.apply_note_template(
                &draft.title,
                &draft.path,
                &draft.markdown,
                None,
                draft.times,
            );
            if self.duplicates == DuplicateHandling::Update {
                if let Ok(old) = self.vault.read_file(&draft.path) {
                    if old == content.as_bytes() {
                        continue; // unchanged: nothing to write, nothing to report
                    }
                }
            }
            match self
                .vault
                .write_file(&draft.path, content.as_bytes(), draft.times)
            {
                Ok(()) => {
                    self.base.claim(&draft.path);
                    self.ctx.report_note_success(&draft.path);
                }
                Err(err) => self.ctx.report_failed_err(&draft.path, err),
            }
        }
    }
}

#[cfg(test)]
#[path = "hostile_tests.rs"]
mod hostile_tests;
