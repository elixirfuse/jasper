//! HTML pages: loose `.html`/`.htm` files, a zip of HTML pages, or an HTML
//! folder tree — each page becomes one markdown note in the jasper vault
//! (port of the reference HTML importer).
//!
//! Three source shapes, unified into one *source tree* addressed by
//! tree-relative paths: loose files sit at the tree root, a zip is unrolled
//! in place of the archive file (its entries keep their archive-relative
//! paths), and a picked folder mirrors its structure. The run happens in
//! two phases, like the reference: a *plan* phase reads every page once to
//! fix its title and destination note (so links between pages resolve to
//! their post-import names), and a *write* phase converts each page —
//! cleanup, attachments, markdown — and writes it. Media sources that live
//! in the source tree are copied into the import's attachments folder and
//! their references rewritten to wikilink embeds; remote (`http`) sources
//! are not downloaded by this portable core and are reported as skipped.

mod convert;
pub(crate) mod links;

#[cfg(test)]
#[path = "html/importer_tests.rs"]
mod importer_tests;

#[cfg(test)]
#[path = "html/hostile_tests.rs"]
mod hostile_tests;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::evernote_enex::{self as data_url, decode_base64};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::{base_name, normalize_vault_path, VaultWriter};
use crate::zipio::ZipSource;
use convert::{convert_document, html_note_title, inspect_document, ConvertOptions};
use links::{
    finalize_links, is_external_link, parent_tree_path, percent_decode, resolve_tree_path,
    root_tree_path, split_link, LinkContext, LinkTarget,
};
use std::collections::{HashMap, HashSet};

/// Fallback extension when a media source has none (the reference's
/// `FALLBACK_EXTENSION`).
const FALLBACK_EXTENSION: [(&str, &str); 3] = [("img", "png"), ("audio", "mp3"), ("video", "mp4")];

/// Importer for HTML.
pub struct HtmlImporter;

impl FormatImporter for HtmlImporter {
    fn id(&self) -> FormatId {
        FormatId::Html
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["html", "htm", "zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "HTML import"
    }

    fn description(&self) -> &'static str {
        "HTML files, a zip of HTML pages, or an HTML folder tree."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let mut run = HtmlRun::new(ctx, opts, vault)?;
        run.run(source);
        Ok(())
    }
}

/// One file of the source tree, addressed by its tree-relative path.
/// Files are held by value (an `Arc` clone) so zip-expanded entries do not
/// borrow the temporary archive tree.
struct TreeFile {
    path: String,
    file: SourceFile,
}

/// One planned page: known title, destination, and heading anchors.
struct PlannedPage {
    tree_path: String,
    /// Tree directory the page sits in (`""` at the tree root).
    dir: String,
    file: SourceFile,
    title: String,
    /// The chosen page title before the `.html`/`.htm` strip; an `h1`
    /// duplicating it is dropped during extraction.
    raw_title: String,
    /// Whether the title came from the `<title>` tag (only then may an
    /// `h1` duplicating it be dropped during extraction).
    title_from_tag: bool,
    /// Vault-relative destination (with `.md`).
    note_path: String,
    /// Whether the write phase should skip this page (duplicate handling
    /// `Skip` on an existing note); links still resolve to it.
    skip_write: bool,
    /// `fragment id -> heading text`.
    headings: HashMap<String, String>,
}

/// The whole import run.
struct HtmlRun<'a> {
    ctx: &'a ImportContext,
    base: ImporterBase,
    vault: &'a dyn VaultWriter,
    duplicates: DuplicateHandling,
    /// Vault-relative destination folder (never empty).
    folder: String,
    attachments_folder: String,
    extract_main: bool,
    /// Attachment size cap in bytes; 0 disables the filter.
    size_limit_bytes: u64,
    /// Every source-tree file by tree path (pages and attachment sources).
    files: Vec<TreeFile>,
    /// Tree paths already in `files`. A linear scan of `files` per new
    /// entry made indexing a large export quadratic.
    file_paths: HashSet<String>,
    /// Indices into `files` of the `.html`/`.htm` pages, in tree order.
    pages: Vec<usize>,
    /// Tree paths of folders holding no files at all (mirrored, but with
    /// no notes).
    empty_folders: Vec<String>,
    /// Desired note path -> first sibling suffix not yet known to be
    /// planned or on disk. Probing ` 1`, ` 2`... from the start for every
    /// page made many same-titled pages plan in quadratic time.
    next_suffix: HashMap<String, u32>,
}

impl<'a> HtmlRun<'a> {
    fn new(
        ctx: &'a ImportContext,
        opts: &ImportOptions,
        vault: &'a dyn VaultWriter,
    ) -> Result<Self> {
        let format_opts = opts.options_for(FormatId::Html.id());
        // The reference records `html-source` but stamps it only on request.
        let save_ids = ImportOptions::bool_option(&format_opts, "saveSourceId", false);
        let base = ImporterBase::new(FormatId::Html, opts).with_source_ids("html-source", save_ids);
        let folder = base.resolve_output_folder(vault, HtmlImporter.default_output_folder())?;
        let extract_main = ImportOptions::bool_option(&format_opts, "extractMainContent", true);
        let size_limit_mb = format_opts
            .get("attachmentSizeLimit")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let size_limit_bytes = if size_limit_mb > 0.0 {
            (size_limit_mb * 1_000_000.0) as u64
        } else {
            0
        };
        let attachments_folder = match opts.attachments_subfolder.as_deref() {
            Some(sub) if !sub.trim().is_empty() => {
                format!("{folder}/{}", util::sanitize_file_path(sub, &folder))
            }
            _ => format!("{folder}/Attachments"),
        };
        vault.create_folder(&attachments_folder)?;
        Ok(Self {
            ctx,
            base,
            vault,
            duplicates: opts.duplicates,
            folder,
            attachments_folder,
            extract_main,
            size_limit_bytes,
            files: Vec::new(),
            file_paths: HashSet::new(),
            pages: Vec::new(),
            empty_folders: Vec::new(),
            next_suffix: HashMap::new(),
        })
    }

    fn run(&mut self, source: &SourceRoot) {
        self.expand_source(source);
        let Some(planned) = self.plan_pages() else {
            return; // cancelled during planning
        };
        let total = planned.len() as u64 * 2 + self.empty_folders.len() as u64;
        self.write_phase(planned, total);
        for folder in self.empty_folders.clone() {
            if self.ctx.should_stop() {
                return;
            }
            if let Err(err) = self
                .base
                .ensure_folder(self.vault, &self.mirror_dir(&folder))
            {
                self.ctx.report_failed_err(&folder, err);
            }
        }
    }

    // -----------------------------------------------------------------
    // Source tree expansion.
    // -----------------------------------------------------------------

    fn expand_source(&mut self, source: &SourceRoot) {
        for entry in &source.entries {
            match entry {
                SourceEntry::Folder(folder) => self.walk_folder(folder, ""),
                SourceEntry::File(file) => match file.extension.as_str() {
                    "zip" => self.expand_zip(file),
                    // Loose files keep their handed path (which may carry
                    // subfolders) as their tree path. A file picked from
                    // disk carries an absolute path; mirroring that would
                    // recreate `Users/<me>/Downloads/` in the vault, so it
                    // contributes only its name.
                    _ => {
                        let tree_path = if std::path::Path::new(&file.fullpath).is_absolute() {
                            file.name.as_str()
                        } else {
                            file.fullpath.as_str()
                        };
                        self.push_file(tree_path, file.clone())
                    }
                },
            }
        }
        self.pages = self
            .files
            .iter()
            .enumerate()
            .filter_map(|(idx, entry)| {
                matches!(entry.file.extension.as_str(), "html" | "htm").then_some(idx)
            })
            .collect();
    }

    /// Mirror a picked folder: its structure is reproduced under the
    /// output folder, hidden components are ignored, and folders holding
    /// no files at all are preserved as empty vault folders.
    fn walk_folder(&mut self, folder: &SourceFolder, dir: &str) {
        let my_dir = if dir.is_empty() {
            folder.name.clone()
        } else {
            format!("{dir}/{}", folder.name)
        };
        if folder.files().is_empty() {
            self.empty_folders.push(my_dir.clone());
        }
        for entry in &folder.children {
            match entry {
                SourceEntry::File(file) => {
                    if !file.name.starts_with('.') {
                        let path = format!("{my_dir}/{}", file.name);
                        self.push_file(&path, file.clone());
                    }
                }
                SourceEntry::Folder(sub) => {
                    if !sub.name.starts_with('.') {
                        self.walk_folder(sub, &my_dir);
                    }
                }
            }
        }
    }

    /// A zip stands in for its contents: entries keep their
    /// archive-relative tree paths (the archive file's name is dropped,
    /// like the reference's `zipContents`).
    fn expand_zip(&mut self, file: &SourceFile) {
        let zip = match ZipSource::from_source(file) {
            Ok(zip) => zip,
            Err(err) => {
                self.ctx.report_failed_err(&file.fullpath, err);
                return;
            }
        };
        let root = match zip.to_source_folder(&file.name) {
            Ok(root) => root,
            Err(err) => {
                self.ctx.report_failed_err(&file.fullpath, err);
                return;
            }
        };
        let prefix = format!("{}/", file.name);
        for entry in root.files() {
            let Some(rel) = entry.fullpath.strip_prefix(&prefix) else {
                continue;
            };
            if rel.split('/').any(|component| component.starts_with('.')) {
                continue;
            }
            self.push_file(rel, entry.clone());
        }
    }

    fn push_file(&mut self, path: &str, file: SourceFile) {
        let normalized = normalize_vault_path(path).unwrap_or_else(|_| path.to_string());
        if !self.file_paths.insert(normalized.clone()) {
            self.ctx.report_skipped(
                path,
                Some("a source entry with this path was already indexed".into()),
            );
            return;
        }
        self.files.push(TreeFile {
            path: normalized,
            file,
        });
    }

    // -----------------------------------------------------------------
    // Planning: one read per page, so links resolve to final names.
    // -----------------------------------------------------------------

    /// Read every page once, fixing its title and destination. Returns
    /// `None` when cancelled mid-plan.
    fn plan_pages(&mut self) -> Option<Vec<PlannedPage>> {
        let total = self.pages.len() as u64 * 2 + self.empty_folders.len() as u64;
        self.ctx.report_progress(0, total);
        let mut planned = Vec::new();
        let mut planned_paths: HashSet<String> = HashSet::new();
        let mut done = 0u64;
        let page_indices: Vec<usize> = self.pages.clone();

        for &idx in &page_indices {
            if self.ctx.should_stop() {
                return None;
            }
            let (tree_path, file) = {
                let entry = &self.files[idx];
                (entry.path.clone(), entry.file.clone())
            };
            self.ctx.status(format!("Processing {}", file.name));
            match self.plan_one(&tree_path, &file, &mut planned_paths) {
                Ok(page) => planned.push(page),
                Err(err) => self.ctx.report_failed_err(&file.fullpath, err),
            }
            done += 1;
            self.ctx.report_progress(done, total);
        }
        Some(planned)
    }

    fn plan_one(
        &mut self,
        tree_path: &str,
        file: &SourceFile,
        planned_paths: &mut HashSet<String>,
    ) -> Result<PlannedPage> {
        let text = file.read_text()?;
        let meta = inspect_document(&text);
        let raw_title = if !meta.title_tag.trim().is_empty() {
            meta.title_tag.trim().to_string()
        } else if !meta.first_heading.trim().is_empty() {
            meta.first_heading.trim().to_string()
        } else {
            file.basename.clone()
        };
        let title = html_note_title(&meta.title_tag, &meta.first_heading, &file.basename);
        let title_from_tag = !meta.title_tag.trim().is_empty();
        let dir = parent_tree_path(tree_path).to_string();
        let parent = self.mirror_dir(&dir);

        let file_name = self.base.note_file_name(&title, &parent);
        let desired = if parent.is_empty() {
            file_name.clone()
        } else {
            format!("{parent}/{file_name}")
        };
        let taken_on_disk = self.vault.exists(&desired);
        // Planned paths are keyed lowercase, like the base's claims: `A.md`
        // and `a.md` are one file on a case-insensitive vault, and the base
        // would write the second elsewhere than this plan links to.
        let taken_in_batch = planned_paths.contains(&desired.to_lowercase());
        let (stem, ext) = match file_name.rfind('.') {
            Some(idx) if idx > 0 => (file_name[..idx].to_string(), file_name[idx..].to_string()),
            _ => (file_name.clone(), String::new()),
        };
        let suffixed = |n: u32| -> String {
            if parent.is_empty() {
                format!("{stem} {n}{ext}")
            } else {
                format!("{parent}/{stem} {n}{ext}")
            }
        };

        let mut skip_write = false;
        let mut candidate = desired.clone();
        // An earlier import of this page (by source id, then path); links
        // are planned against it. `None` with the path taken on disk means
        // the note there records another page, so this one needs a sibling.
        let earlier = match self.duplicates {
            DuplicateHandling::CreateCopy => None,
            _ => self
                .base
                .previously_imported(self.vault, &desired, Some(tree_path))
                .filter(|path| !planned_paths.contains(&path.to_lowercase())),
        };
        let another_on_disk = taken_on_disk && earlier.is_none();
        if let Some(path) = earlier {
            candidate = path;
            skip_write = self.duplicates == DuplicateHandling::Skip;
        } else {
            match self.duplicates {
                // The existing note is this page's own, but a second batch page
                // with the same destination gets its own sibling, as does a
                // page whose path holds another page's note.
                DuplicateHandling::Skip | DuplicateHandling::Update => {
                    if taken_in_batch || another_on_disk {
                        let mut n = self.next_suffix.get(&desired).copied().unwrap_or(1);
                        loop {
                            if !planned_paths.contains(&candidate.to_lowercase()) {
                                if !self.vault.exists(&candidate) {
                                    break;
                                }
                                // Skip takes the sibling its last run wrote for
                                // this page, instead of adding one per run.
                                if taken_in_batch
                                    && self.duplicates == DuplicateHandling::Skip
                                    && self.base.previously_imported(
                                        self.vault,
                                        &candidate,
                                        Some(tree_path),
                                    ) == Some(candidate.clone())
                                {
                                    skip_write = true;
                                    break;
                                }
                            }
                            candidate = suffixed(n);
                            n += 1;
                        }
                        self.next_suffix.insert(desired.clone(), n);
                    }
                }
                DuplicateHandling::CreateCopy => {
                    if taken_on_disk || taken_in_batch {
                        let mut n = self.next_suffix.get(&desired).copied().unwrap_or(1);
                        while planned_paths.contains(&candidate.to_lowercase())
                            || self.vault.exists(&candidate)
                        {
                            candidate = suffixed(n);
                            n += 1;
                        }
                        self.next_suffix.insert(desired.clone(), n);
                    }
                }
            }
        }
        planned_paths.insert(candidate.to_lowercase());

        Ok(PlannedPage {
            tree_path: tree_path.to_string(),
            dir,
            file: file.clone(),
            title,
            raw_title,
            title_from_tag,
            note_path: candidate,
            skip_write,
            headings: meta.headings,
        })
    }

    /// The vault path mirroring a source-tree directory: every component
    /// is sanitized, and an existing vault folder's casing wins
    /// (case-insensitively), so `site/` imports into an existing `Site`.
    fn mirror_dir(&self, dir: &str) -> String {
        let mut built = self.folder.clone();
        for component in dir.split('/').filter(|c| !c.is_empty()) {
            let mut name = util::sanitize_file_name(component, &built);
            if let Some(existing) = self
                .vault
                .list_dir(&built)
                .into_iter()
                .find(|n| n.eq_ignore_ascii_case(&name))
            {
                name = existing;
            }
            built = format!("{built}/{name}");
        }
        normalize_vault_path(&built).unwrap_or(built)
    }

    // -----------------------------------------------------------------
    // Writing: convert each page and resolve its links.
    // -----------------------------------------------------------------

    fn write_phase(&mut self, planned: Vec<PlannedPage>, total: u64) {
        // Wikilink targets: a note uses its short name only when no other
        // planned note shares that name; otherwise the full vault path
        // (minus `.md`), which always resolves.
        let mut note_stems: HashMap<String, usize> = HashMap::new();
        for page in &planned {
            let stem = short_note_name(&page.note_path);
            *note_stems.entry(stem).or_insert(0) += 1;
        }
        let pages_index: HashMap<String, LinkTarget> = planned
            .iter()
            .map(|page| {
                let base = page
                    .note_path
                    .strip_suffix(".md")
                    .unwrap_or(&page.note_path);
                let stem = short_note_name(&page.note_path);
                let wikilink = if note_stems.get(&stem).copied().unwrap_or(0) == 1 {
                    stem
                } else {
                    base.to_string()
                };
                (
                    page.tree_path.clone(),
                    LinkTarget::page(&page.note_path, wikilink, page.headings.clone()),
                )
            })
            .collect();

        let mut attachments = AttachmentIndex::default();
        let mut done = planned.len() as u64;

        let files_by_path: HashMap<&str, &TreeFile> =
            self.files.iter().map(|f| (f.path.as_str(), f)).collect();
        for page in planned {
            if self.ctx.should_stop() {
                return;
            }
            done += 1;
            self.ctx.report_progress(done, total);

            let parent = self.mirror_dir(&page.dir);
            if page.skip_write {
                // Planned onto an existing note with duplicate handling
                // `Skip`; links still resolve to the existing note.
                self.ctx
                    .report_skipped(&page.title, Some("already in vault".into()));
                continue;
            }
            if let Err(err) = self.base.ensure_folder(self.vault, &parent) {
                self.ctx.report_failed_err(&page.file.fullpath, err);
                continue;
            }
            self.ctx.status(format!("Converting {}", page.file.name));

            let mut sink = AttachmentSink {
                ctx: self.ctx,
                base: &self.base,
                vault: self.vault,
                folder: &self.attachments_folder,
                size_limit: self.size_limit_bytes,
                files_by_path: &files_by_path,
                page_dir: page.dir.clone(),
                page_root: root_tree_path(&page.tree_path),
                by_tree: &mut attachments.by_tree,
                by_vault: &mut attachments.by_vault,
                names: &mut attachments.names,
            };
            let converted = convert_page(&page, self.extract_main, &mut sink);
            let converted = match converted {
                Ok(converted) => converted,
                Err(err) => {
                    self.ctx.report_failed_err(&page.file.fullpath, err);
                    continue;
                }
            };

            let headings = page.headings.clone();
            let page_dir = page.dir.clone();
            let page_root = root_tree_path(&page.tree_path).to_string();
            let cx = LinkContext {
                page_dir: &page_dir,
                page_root: &page_root,
                headings: &headings,
                pages: &pages_index,
                attachments_by_tree: &attachments.by_tree,
                attachments_by_vault: &attachments.by_vault,
            };
            let markdown = finalize_links(&converted, &cx);

            let mut variables = serde_json::Map::new();
            variables.insert(
                "url".into(),
                serde_json::Value::String(page.tree_path.clone()),
            );
            variables.insert(
                "title".into(),
                serde_json::Value::String(page.title.clone()),
            );
            match self.base.write_note(
                self.ctx,
                self.vault,
                &parent,
                &page.title,
                &markdown,
                NoteWrite {
                    source_id: Some(page.tree_path.clone()),
                    times: page.file.times(),
                    template_variables: Some(variables),
                },
            ) {
                Ok(outcome) => {
                    if outcome.written() {
                        self.ctx.report_note_success(&page.file.fullpath);
                    }
                }
                Err(err) => self.ctx.report_failed_err(&page.file.fullpath, err),
            }
        }
    }
}

/// The note's name without folder or `.md`.
fn short_note_name(note_path: &str) -> String {
    let base = note_path.strip_suffix(".md").unwrap_or(note_path);
    base_name(base).to_string()
}

/// Written attachments, indexed for link resolution and wikilink naming.
#[derive(Default)]
struct AttachmentIndex {
    by_tree: HashMap<String, LinkTarget>,
    by_vault: HashMap<String, LinkTarget>,
    /// Lowercased file name -> the vault path that is linked by it.
    names: HashMap<String, String>,
}

/// Per-page attachment resolution state (everything the media pass needs
/// to copy a source-tree file into the attachments folder).
struct AttachmentSink<'a> {
    ctx: &'a ImportContext,
    base: &'a ImporterBase,
    vault: &'a dyn VaultWriter,
    folder: &'a str,
    size_limit: u64,
    files_by_path: &'a HashMap<&'a str, &'a TreeFile>,
    page_dir: String,
    /// Site root for `/`-anchored sources: the page's first tree component.
    page_root: &'a str,
    by_tree: &'a mut HashMap<String, LinkTarget>,
    by_vault: &'a mut HashMap<String, LinkTarget>,
    names: &'a mut HashMap<String, String>,
}

impl AttachmentSink<'_> {
    /// Resolve one media source to a written attachment's vault path, or
    /// `None` to leave the element untouched. Scheme'd and `//host` URLs
    /// are external (this portable core does not fetch); everything else
    /// must resolve to a file in the source tree.
    fn resolve(&mut self, raw: &str, tag: &str) -> Option<String> {
        if raw.starts_with("data:") {
            return self.write_inline(raw);
        }
        let (path_part, _) = split_link(raw);
        if path_part.is_empty() || is_external_link(&path_part) {
            self.ctx
                .report_skipped(raw, Some("external media is not downloaded".into()));
            return None;
        }
        let candidates = if path_part.starts_with('/') {
            vec![
                resolve_tree_path(self.page_root, &path_part),
                resolve_tree_path("", &path_part),
            ]
        } else {
            vec![resolve_tree_path(&self.page_dir, &path_part)]
        };
        let found = candidates
            .into_iter()
            .find_map(|path| Some((*self.files_by_path.get(path.as_str())?, path)));
        let Some((entry, tree_path)) = found else {
            self.ctx
                .report_skipped(raw, Some("not among the picked files".into()));
            return None;
        };
        if let Some(existing) = self.by_tree.get(&tree_path) {
            return Some(existing.full.clone());
        }
        let bytes = match entry.file.read_bytes() {
            Ok(bytes) => bytes,
            Err(err) => {
                self.ctx.report_failed_err(raw, err);
                return None;
            }
        };
        if self.size_limit > 0 && bytes.len() as u64 > self.size_limit {
            self.ctx
                .report_skipped(raw, Some("larger than the attachment size limit".into()));
            return None;
        }

        // Name: the source file's name, keeping its extension when it has
        // one; otherwise a fallback by element kind (or nothing, for
        // non-media elements).
        let source_name = base_name(&entry.path).to_string();
        let mut name = source_name.clone();
        if entry.file.extension.is_empty() {
            let Some(ext) = FALLBACK_EXTENSION
                .iter()
                .find(|(element, _)| element.eq_ignore_ascii_case(tag))
                .map(|(_, ext)| *ext)
            else {
                self.ctx
                    .report_skipped(raw, Some("media element without a usable extension".into()));
                return None;
            };
            name = format!("{source_name}.{ext}");
        }

        let vault_path = match self.base.write_attachment(
            self.ctx,
            self.vault,
            self.folder,
            &name,
            &bytes,
            entry.file.times(),
        ) {
            Ok(Some(path)) => path,
            Ok(None) => return None, // skipped by duplicate handling; reported
            Err(err) => {
                self.ctx.report_failed_err(raw, err);
                return None;
            }
        };

        let target = self.link_to(&vault_path);
        self.by_tree.insert(tree_path, target);
        Some(vault_path)
    }

    /// Write an inline (`data:`) media source as an attachment. Left in the
    /// page, its base64 counts against the converter's input limit and lands
    /// in the note. `None` (the element stays as it was) when the URL is not
    /// media or does not decode.
    fn write_inline(&mut self, raw: &str) -> Option<String> {
        let (mime, base64, payload) = data_url::parse_data_url(raw)?;
        let ext = crate::mime::extension_for_mime(&mime);
        let kind = mime.split('/').next().unwrap_or("").to_ascii_lowercase();
        if ext.is_empty() || !matches!(kind.as_str(), "image" | "audio" | "video") {
            return None;
        }
        let bytes = if base64 {
            decode_base64(payload)?
        } else {
            data_url::percent_decode(payload)?.into_bytes()
        };
        let name = format!("embedded.{ext}");
        if self.size_limit > 0 && bytes.len() as u64 > self.size_limit {
            self.ctx
                .report_skipped(name, Some("larger than the attachment size limit".into()));
            return None;
        }
        // No times: every inline image shares one name, and matching times
        // would let a re-import take a different image for this one.
        let written = self.base.write_attachment(
            self.ctx,
            self.vault,
            self.folder,
            &name,
            &bytes,
            FileTimes::default(),
        );
        match written {
            Ok(path) => {
                let path = path?;
                if !self.by_vault.contains_key(&path) {
                    self.link_to(&path);
                }
                Some(path)
            }
            Err(err) => {
                self.ctx.report_failed_err(name, err);
                None
            }
        }
    }

    /// Index a written attachment for link resolution.
    fn link_to(&mut self, vault_path: &str) -> LinkTarget {
        // Wikilink text: the file's name when no other attachment of this
        // run has it, else the vault path. Always with the extension:
        // `![[diagram]]` is the note `diagram.md`, often the very page the
        // image is on.
        let name = base_name(vault_path);
        let owner = self
            .names
            .entry(name.to_lowercase())
            .or_insert_with(|| vault_path.to_string());
        let text = if owner == vault_path {
            name.to_string()
        } else {
            vault_path.to_string()
        };
        let target = LinkTarget::attachment(vault_path, text);
        self.by_vault.insert(vault_path.to_string(), target.clone());
        let decoded = percent_decode(vault_path);
        if decoded != vault_path {
            self.by_vault.insert(decoded, target.clone());
        }
        target
    }
}

/// Convert one page: cleanup, media attachment resolution, markdown. The
/// sink reports every source it declines (external, missing, oversized),
/// so the converter's own skip list needs no second report here.
fn convert_page(
    page: &PlannedPage,
    extract_main: bool,
    sink: &mut AttachmentSink<'_>,
) -> Result<String> {
    let html = page.file.read_text()?;
    let converted = {
        let mut resolve = |raw: &str, tag: &str| sink.resolve(raw, tag);
        let options = ConvertOptions {
            extract_main,
            note_title: &page.raw_title,
            title_from_tag: page.title_from_tag,
            resolve_attachment: &mut resolve,
        };
        convert_document(&html, options)
    };
    if converted.plain_text {
        sink.ctx.report_failed(
            &page.file.fullpath,
            Some("too large to convert; imported as plain text without formatting".into()),
        );
    }
    Ok(converted.markdown)
}
