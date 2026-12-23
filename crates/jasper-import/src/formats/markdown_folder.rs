//! Folders of existing markdown notes (port of `markdown.ts` around its
//! `markdown/convert.ts` conversion core).
//!
//! The picked tree is mirrored into the output folder: markdown notes
//! (`.md`/`.markdown`, plus `.txt` files that become notes) keep their
//! markdown (optionally with inline `#tags` moved into frontmatter, and
//! the vault's list formatting applied), every other file comes across as
//! an attachment beside its notes, hidden dot-files are left behind, and
//! empty folders still materialize. Notes are written before attachments
//! so a final pass can repair the links between renamed notes: when the
//! import standardized formatting, every resolvable note link becomes the
//! vault's own wikilink form; otherwise only links whose target moved are
//! repaired in place.

mod convert;
#[cfg(test)]
#[path = "markdown_folder/convert_tests.rs"]
mod convert_tests;
#[cfg(test)]
#[path = "markdown_folder/hostile_tests.rs"]
mod hostile_tests;
#[cfg(test)]
#[path = "markdown_folder/importer_tests.rs"]
mod importer_tests;
#[cfg(test)]
#[path = "markdown_folder/link_tests.rs"]
mod link_tests;
mod links;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::vault::VaultWriter;

/// The extensions that make a source file a note (the reference's
/// markdown extensions plus the text files that become notes).
const NOTE_EXTS: [&str; 3] = ["md", "markdown", "txt"];

/// Importer for Markdown folder.
pub struct MarkdownFolderImporter;

/// Per-run settings read from `format_options["markdown"]`.
#[derive(Debug, Clone)]
struct FolderSettings {
    standardize: bool,
    tags_as_properties: bool,
    use_tab: bool,
}

impl FolderSettings {
    fn from_options(opts: &ImportOptions) -> Self {
        let map = opts.options_for("markdown");
        Self {
            standardize: ImportOptions::bool_option(&map, "standardizeFormatting", true),
            tags_as_properties: ImportOptions::bool_option(&map, "tagsAsProperties", false),
            use_tab: ImportOptions::bool_option(&map, "useTab", false),
        }
    }
}

/// One planned destination: a source file and the folder it lands in.
struct PlannedItem<'a> {
    /// Path of the file within the source tree (`Notes/Index.md`).
    source_rel: String,
    /// Vault-relative output folder for the item.
    parent_out: String,
    file: &'a SourceFile,
    note: bool,
}

/// Per-run state.
struct FolderRun<'a> {
    ctx: &'a ImportContext,
    base: &'a ImporterBase,
    vault: &'a dyn VaultWriter,
    folder: String,
    settings: FolderSettings,
    duplicates: DuplicateHandling,
    index: links::ImportedPathIndex,
    /// Notes written this run: (source path, vault path, source times),
    /// for the link pass.
    markdown_files: Vec<(String, String, FileTimes)>,
    /// Whether any planned path differs from its source path, or any note
    /// carries an absolute link — either breaks source links.
    links_need_repair: bool,
}

impl FolderRun<'_> {
    /// Whether the destination tree moved relative to the source tree.
    fn note_planned_path(&mut self, source_rel: &str, output_path: &str) {
        let relative = if !self.folder.is_empty() {
            match output_path.strip_prefix(&format!("{}/", self.folder)) {
                Some(rest) => rest,
                None => output_path,
            }
        } else {
            output_path
        };
        if links::normalize_tree_path(source_rel).to_lowercase() != relative.to_lowercase() {
            self.links_need_repair = true;
        }
    }

    /// Find an existing attachment with identical bytes beside its notes,
    /// so recognized copies are reused instead of duplicated.
    fn find_reusable_attachment(&self, folder: &str, name: &str, bytes: &[u8]) -> Option<String> {
        let (stem, ext) = match name.rfind('.') {
            Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
            _ => (name, ""),
        };
        let candidate = |n: u32| -> String {
            let candidate = if n == 0 {
                name.to_string()
            } else {
                format!("{stem} {n}{ext}")
            };
            if folder.is_empty() {
                candidate
            } else {
                format!("{folder}/{candidate}")
            }
        };
        for n in 0..50u32 {
            let path = candidate(n);
            if self.vault.exists(&path)
                && self
                    .vault
                    .file_size(&path)
                    .is_none_or(|sz| sz == bytes.len() as u64)
                && self
                    .vault
                    .read_file(&path)
                    .map(|existing| existing == bytes)
                    .unwrap_or(false)
            {
                return Some(path);
            }
        }
        None
    }
}

impl FormatImporter for MarkdownFolderImporter {
    fn id(&self) -> FormatId {
        FormatId::MarkdownFolder
    }

    fn extensions(&self) -> &'static [&'static str] {
        // `.txt` and zipped folders are imported too; the picker filter
        // must offer them.
        &["md", "markdown", "txt", "zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Markdown"
    }

    fn description(&self) -> &'static str {
        "Folders of existing markdown notes (tree mirrored, links repaired)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        if source.entries.is_empty() {
            ctx.report_message("pick at least one file to import");
            return Ok(());
        }

        let base = ImporterBase::new(FormatId::MarkdownFolder, opts);
        let folder = base.resolve_output_folder(vault, self.default_output_folder())?;
        let settings = FolderSettings::from_options(opts);
        let duplicates = opts.duplicates;

        let mut run = FolderRun {
            ctx,
            base: &base,
            vault,
            folder: folder.clone(),
            settings,
            duplicates,
            index: links::ImportedPathIndex::new(),
            markdown_files: Vec::new(),
            links_need_repair: false,
        };

        // Plan every destination first: folders are mirrored (and created)
        // up front so notes win name collisions and links can resolve.
        let mut plan: Vec<PlannedItem> = Vec::new();
        // Expanded archive picks; held outside the plan loop so the
        // planned items can borrow from them.
        let mut archives: Vec<SourceFolder> = Vec::new();
        for entry in &source.entries {
            if ctx.should_stop() {
                return Ok(());
            }
            match entry {
                SourceEntry::Folder(picked) => {
                    let out = self.mirror_folder(&mut run, &picked.name, &folder)?;
                    plan_folder(&mut run, picked, &picked.name, &out, &mut plan)?;
                }
                SourceEntry::File(file) => {
                    if is_hidden(&file.name) {
                        continue;
                    }
                    if file.extension == "zip" {
                        // An archive pick expands into its folder tree, so
                        // relative links keep their neighboring files.
                        if let Some(archive) = expand_zip(&mut run, file)? {
                            archives.push(archive);
                        }
                        continue;
                    }
                    plan.push(PlannedItem {
                        source_rel: file.name.clone(),
                        parent_out: folder.clone(),
                        file,
                        note: is_note_ext(&file.extension),
                    });
                }
            }
        }
        for archive in &archives {
            if ctx.should_stop() {
                return Ok(());
            }
            // An archive pick expands to its contents directly: the
            // container name is display sugar, not a mirrored folder. The
            // folder structure is derived from the file paths (zip archives
            // carry files, not folder entries).
            let root_prefix = format!("{}/", archive.name);
            let mut dir_map: std::collections::HashMap<String, String> =
                std::collections::HashMap::new();
            for file in archive.files() {
                if ctx.should_stop() {
                    return Ok(());
                }
                let Some(rel) = file.fullpath.strip_prefix(&root_prefix) else {
                    continue;
                };
                if rel.is_empty() {
                    continue;
                }
                let components: Vec<&str> = rel.split('/').collect();
                if components.iter().any(|component| is_hidden(component)) {
                    continue;
                }

                let mut parent_out = folder.clone();
                let mut source_dir = String::new();
                for component in &components[..components.len() - 1] {
                    source_dir = if source_dir.is_empty() {
                        (*component).to_string()
                    } else {
                        format!("{source_dir}/{component}")
                    };
                    parent_out = match dir_map.get(&source_dir) {
                        Some(existing) => existing.clone(),
                        None => {
                            let out = self.mirror_folder(&mut run, component, &parent_out)?;
                            dir_map.insert(source_dir.clone(), out.clone());
                            out
                        }
                    };
                }

                plan.push(PlannedItem {
                    source_rel: rel.to_string(),
                    parent_out,
                    file,
                    note: is_note_ext(&file.extension),
                });
            }
        }

        // Notes first: they win path collisions regardless of source order.
        let total = plan.len() as u64;
        ctx.report_progress(0, total);
        let mut done = 0u64;
        for item in plan.iter().filter(|item| item.note) {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Importing {}", item.file.name));
            if let Err(err) = import_note(&mut run, item) {
                ctx.report_failed_err(&item.file.fullpath, err);
            }
            done += 1;
            ctx.report_progress(done, total);
        }
        for item in plan.iter().filter(|item| !item.note) {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Importing {}", item.file.name));
            if let Err(err) = import_attachment(&mut run, item) {
                ctx.report_failed_err(&item.file.fullpath, err);
            }
            done += 1;
            ctx.report_progress(done, total);
        }

        finalize_links(&mut run);
        Ok(())
    }
}

impl MarkdownFolderImporter {
    /// Mirror a source folder (by its name) into the destination tree,
    /// creating it. Existing folders are reused — unless the run asks for
    /// copies, which number the folder rather than the notes inside it.
    fn mirror_folder(&self, run: &mut FolderRun, name: &str, parent_out: &str) -> Result<String> {
        let sanitized = crate::util::sanitize_file_name(name, parent_out);
        let desired = join_path(parent_out, &sanitized);
        let reuse_existing = run.duplicates != DuplicateHandling::CreateCopy;
        let target = if reuse_existing && run.vault.is_folder(&desired) {
            desired
        } else {
            run.base
                .unique_folder_path(run.vault, parent_out, &sanitized)
        };
        run.vault.create_folder(&target)?;
        run.base.claim(&target);
        Ok(target)
    }
}

/// Expand a picked archive into a source folder; a broken archive is
/// reported and skipped.
fn expand_zip(run: &mut FolderRun, file: &SourceFile) -> Result<Option<SourceFolder>> {
    match crate::zipio::ZipSource::from_source(file) {
        Ok(zip) => match zip.to_source_folder(&file.name) {
            Ok(folder) => Ok(Some(folder)),
            Err(err) => {
                run.ctx.report_failed_err(&file.fullpath, err);
                Ok(None)
            }
        },
        Err(err) => {
            run.ctx.report_failed_err(&file.fullpath, err);
            Ok(None)
        }
    }
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn is_note_ext(extension: &str) -> bool {
    NOTE_EXTS.contains(&extension)
}

fn join_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// Plan a folder subtree: mirror its subfolders, list its files.
fn plan_folder<'a>(
    run: &mut FolderRun,
    folder: &'a SourceFolder,
    parent_source: &str,
    parent_out: &str,
    plan: &mut Vec<PlannedItem<'a>>,
) -> Result<()> {
    for entry in &folder.children {
        if run.ctx.should_stop() {
            return Ok(());
        }
        match entry {
            SourceEntry::Folder(sub) => {
                if is_hidden(&sub.name) {
                    continue;
                }
                let importer = MarkdownFolderImporter;
                let out = importer.mirror_folder(run, &sub.name, parent_out)?;
                let child_source = join_path(parent_source, &sub.name);
                plan_folder(run, sub, &child_source, &out, plan)?;
            }
            SourceEntry::File(file) => {
                if is_hidden(&file.name) {
                    continue;
                }
                plan.push(PlannedItem {
                    source_rel: join_path(parent_source, &file.name),
                    parent_out: parent_out.to_string(),
                    file,
                    note: is_note_ext(&file.extension),
                });
            }
        }
    }
    Ok(())
}

/// Import one planned note.
fn import_note(run: &mut FolderRun, item: &PlannedItem) -> Result<()> {
    let content = item.file.read_text()?;
    let converted = convert::convert_markdown_note(&content, run.settings.tags_as_properties);

    // Moving under an output root changes only absolute source links.
    if !run.links_need_repair && convert::has_absolute_link(&converted.markdown) {
        run.links_need_repair = true;
    }

    let final_markdown = if run.settings.standardize {
        crate::markdown_output::formatted_markdown(
            &converted.markdown,
            Some(&crate::markdown_output::markdown_output_for(
                run.settings.use_tab,
            )),
        )
    } else {
        converted.markdown
    };

    let outcome = run.base.write_note(
        run.ctx,
        run.vault,
        &item.parent_out,
        &item.file.basename,
        &final_markdown,
        NoteWrite {
            source_id: None,
            times: item.file.times(),
            template_variables: None,
        },
    )?;

    run.index.remember(&item.source_rel, outcome.path());
    run.note_planned_path(&item.source_rel, outcome.path());
    if outcome.written() {
        run.markdown_files.push((
            item.source_rel.clone(),
            outcome.path().to_string(),
            item.file.times(),
        ));
        run.ctx.report_note_success(&item.file.name);
    }
    Ok(())
}

/// Import one planned attachment (any non-note file comes across verbatim,
/// beside its notes).
fn import_attachment(run: &mut FolderRun, item: &PlannedItem) -> Result<()> {
    let bytes = item.file.read_bytes()?;
    let times = item.file.times();
    // The name `write_attachment` gives it, or a re-import adds a copy.
    let clean = crate::util::sanitize_attachment_name(&item.file.name, &item.parent_out);

    if let Some(existing) = run.find_reusable_attachment(&item.parent_out, &clean, &bytes) {
        let reason = if run.duplicates == DuplicateHandling::Skip {
            "already in vault"
        } else {
            "unchanged since import"
        };
        run.ctx
            .report_skipped(&item.file.name, Some(reason.to_string()));
        run.index.remember(&item.source_rel, &existing);
        run.note_planned_path(&item.source_rel, &existing);
        return Ok(());
    }

    let placed = run.base.write_attachment(
        run.ctx,
        run.vault,
        &item.parent_out,
        &item.file.name,
        &bytes,
        times,
    )?;
    if let Some(path) = placed {
        run.index.remember(&item.source_rel, &path);
        run.note_planned_path(&item.source_rel, &path);
    }
    Ok(())
}

/// Repair links between imported notes once every destination exists.
/// Notes that were left untouched carry no run-written links to repair.
fn finalize_links(run: &mut FolderRun) {
    if run.markdown_files.is_empty() || !(run.settings.standardize || run.links_need_repair) {
        return;
    }

    let ctx = run.ctx;
    run.index
        .count_vault_files(run.vault, &|| ctx.should_stop());

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (source_rel, output_path, times) in &run.markdown_files {
        if !seen.insert(output_path.clone()) {
            continue;
        }
        let Ok(content) = run.vault.read_file(output_path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&content).into_owned();
        let rewritten = links::rewrite_links(
            &text,
            source_rel,
            output_path,
            run.settings.standardize,
            &run.index,
        );
        if rewritten != text {
            // The rewrite is a second write of the same note: pass the
            // source times again, or the restored modified time is lost.
            if let Err(err) = run
                .vault
                .write_file(output_path, rewritten.as_bytes(), *times)
            {
                run.ctx.report_failed_err(source_rel, err);
            }
        }
    }
}
