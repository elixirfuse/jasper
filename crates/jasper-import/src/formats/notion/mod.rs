//! Notion HTML/zip exports (port of the reference `formats/notion.ts`).
//!
//! Notion exports a workspace as a zip of HTML pages with UUID-suffixed
//! names, per-page asset files, and CSV siblings for databases. This
//! importer walks the export twice, like the reference: a pass to record
//! what every page and attachment is (so links between them resolve to
//! their post-import names), and a write pass that converts each page and
//! copies each asset into the jasper vault. CSV database siblings are
//! skipped — every row arrives as its own HTML page with a property table
//! that becomes frontmatter. A Markdown & CSV export (Notion's default) is
//! named as such and rejected rather than failing namelessly.
//!
//! Page structure mirrors the export: parent pages nest their children
//! under a folder of the same name (folder-note layout), page titles come
//! from each page's `<title>`, and `created`/`edited` property rows become
//! the written file's timestamps.

pub mod clean;
pub mod convert;
pub mod dates;
pub mod dom;
pub mod info;
mod passes;
pub mod utils;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteOutcome, NoteWrite};
use crate::formats::notion::clean::{clean_duplicates, flag_ambiguous_names, EarlierNote};
use crate::formats::notion::convert::convert_html_to_markdown;
use crate::formats::notion::dates::export_year;
use crate::formats::notion::info::{
    get_path_for_file, parse_file_info, NotionResolverInfo, PathEntry,
};
use crate::formats::notion::utils::get_notion_id;
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceLoader, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::source_ids;
use crate::vault::{normalize_vault_path, parent_of, VaultWriter};
use crate::zipio::ZipSource;
use std::collections::HashSet;
use std::sync::Arc;

/// The failure reason when the picked export is Markdown & CSV instead of
/// the HTML export this importer reads.
const MARKDOWN_EXPORT_REASON: &str =
    "Notion exported Markdown & CSV; re-export as HTML and pick that zip";

/// The skip reason for pages without a `page-body` div.
const NO_PAGE_BODY_REASON: &str = "this page has no body to import";

/// Importer for Notion HTML/zip exports.
pub struct NotionImporter;

impl FormatImporter for NotionImporter {
    fn id(&self) -> FormatId {
        FormatId::Notion
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Notion"
    }

    fn description(&self) -> &'static str {
        "Notion HTML/zip exports."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let format_opts = opts.options_for(FormatId::Notion.id());
        let save_ids = ImportOptions::bool_option(&format_opts, "saveSourceId", true);
        let base = ImporterBase::new(FormatId::Notion, opts)
            .with_source_ids(crate::formats::notion_api::NOTION_ID_PROPERTY, save_ids);
        let folder = base.resolve_output_folder(vault, NotionImporter.default_output_folder())?;
        let parents_in_subfolders =
            ImportOptions::bool_option(&format_opts, "parentsInSubfolders", true);
        let single_line_breaks =
            ImportOptions::bool_option(&format_opts, "singleLineBreaks", false);
        // The attachment location: unset means `<output>/Attachments`;
        // `./` writes beside each note and `./sub` into a `sub/` folder
        // beside each note; any other value (including `/`, the vault
        // root) is a vault path.
        let attachment_path = match opts.attachments_subfolder.as_deref() {
            None => format!("{folder}/Attachments"),
            Some(path) => path.to_string(),
        };

        let mut info = NotionResolverInfo::new(attachment_path, single_line_breaks);

        // Expand the picked sources into export entries (zips recurse,
        // hidden paths and the synthetic export root go).
        let entries = expand_source(ctx, source);

        // Pass 1: index every page and attachment.
        ctx.status("Looking for pages and attachments...");
        let mut total = 0usize;
        for entry in &entries {
            if ctx.should_stop() {
                return Ok(());
            }
            let parse_entry = match entry.as_parse_entry() {
                Ok(parse_entry) => parse_entry,
                Err(err) => {
                    ctx.report_failed_err(&entry.display, err);
                    continue;
                }
            };
            match parse_file_info(&mut info, &parse_entry) {
                Ok(()) => {
                    let (pages, attachments) = info.counts();
                    total = pages + attachments;
                    ctx.report_progress(0, total as u64);
                }
                Err(_) => ctx.report_skipped(&entry.display, None),
            }
        }
        if ctx.should_stop() {
            return Ok(());
        }
        if total == 0 {
            return Ok(());
        }

        // Names are settled before anything is written, so wikilinks
        // written during conversion resolve to their final titles.
        ctx.status("Resolving links...");
        info.resolve_timestamps();
        let existing = vault_existing_paths(vault);
        let find_earlier = |path: &str, id: &str| earlier_note(&base, vault, path, id, save_ids);
        // `CreateCopy` never looks for one: everything gets a new name.
        let reuse = base.duplicates() != DuplicateHandling::CreateCopy;
        clean_duplicates(
            &mut info,
            &existing,
            &target_folder(&folder),
            parents_in_subfolders,
            reuse.then_some(&find_earlier as EarlierNote),
        );

        // Create every destination folder up front.
        let mut flat_folders: HashSet<String> = HashSet::new();
        flat_folders.insert(folder.clone());
        for page in info.pages().filter(|page| page.earlier_path.is_none()) {
            flat_folders.insert(format!(
                "{}/{}",
                folder,
                get_path_for_file(
                    &info,
                    PathEntry {
                        path: &page.path,
                        parent_ids: &page.parent_ids,
                    }
                )
            ));
        }
        for attachment in info.attachments() {
            flat_folders.insert(attachment.target_parent_folder.clone());
        }
        for folder_path in flat_folders {
            if ctx.should_stop() {
                return Ok(());
            }
            let cleaned = folder_path.trim_end_matches('/').to_string();
            if let Err(err) = ensure_folder(vault, &cleaned) {
                ctx.report_failed_err(&cleaned, err);
            }
        }

        // Pass 2: convert pages and write attachments.
        let mut current = 0u64;
        let mut warned: HashSet<String> = HashSet::new();
        ctx.status("Starting import...");
        if reuse {
            // Only writing an attachment shows whether an earlier copy is
            // reused, so they go first and the links use what came out.
            for entry in entries.iter().filter(|entry| entry.extension != "html") {
                if ctx.should_stop() {
                    return Ok(());
                }
                current += 1;
                ctx.report_progress(current, total as u64);
                if let Some(landed) = import_attachment(ctx, &base, vault, &info, entry) {
                    if let Some(attachment) = info.attachment_mut(&entry.path) {
                        attachment.name_with_extension =
                            landed.rsplit('/').next().unwrap_or(&landed).to_string();
                    }
                }
            }
        }
        flag_ambiguous_names(&mut info, &existing);
        for entry in &entries {
            if ctx.should_stop() {
                return Ok(());
            }
            let is_page = entry.extension == "html";
            if reuse && !is_page {
                continue;
            }
            current += 1;
            ctx.report_progress(current, total as u64);

            if is_page {
                import_page(ctx, &base, vault, &info, entry, &folder, &mut warned);
            } else {
                import_attachment(ctx, &base, vault, &info, entry);
            }
        }
        Ok(())
    }
}

/// The note an earlier import wrote for page `id`, claimed for it. A file
/// at `path` that does not record the id is someone else's and keeps its
/// name to itself, unless the user turned ids off and only the path is
/// left to go by.
fn earlier_note(
    base: &ImporterBase,
    vault: &dyn VaultWriter,
    path: &str,
    id: &str,
    save_ids: bool,
) -> Option<String> {
    let found = base.previously_imported(vault, path, Some(id))?;
    if save_ids {
        let too_large = vault
            .file_size(&found)
            .is_some_and(|len| len > source_ids::MAX_TEXT_FILE_SIZE);
        if too_large {
            return None;
        }
        let text = vault.read_file(&found).ok()?;
        let property = crate::formats::notion_api::NOTION_ID_PROPERTY;
        if source_ids::recorded_id(&String::from_utf8_lossy(&text), property)? != id {
            return None;
        }
    }
    base.claim(&found);
    Some(found)
}

fn target_folder(folder: &str) -> String {
    format!("{folder}/")
}

/// `createFolders` with a report on failure; empty maps to the root.
fn ensure_folder(vault: &dyn VaultWriter, path: &str) -> Result<String> {
    let normalized = normalize_vault_path(path)?;
    if !normalized.is_empty() {
        vault.create_folder(&normalized)?;
    }
    Ok(normalized)
}

/// One export entry after zip expansion.
struct ExportEntry {
    /// Display path for reports (zip name prefix kept, like the reference).
    display: String,
    /// Tree-relative working path (synthetic export root stripped).
    path: String,
    name: String,
    extension: String,
    file: SourceFile,
}

/// Lazy loader over one entry of a shared archive (bytes stay in the
/// archive; each read pulls only the entry).
struct SharedZip {
    zip: Arc<ZipSource>,
    entry: String,
}

impl SourceLoader for SharedZip {
    fn read(&self) -> Result<Vec<u8>> {
        self.zip.read_entry(&self.entry)
    }
}

impl ExportEntry {
    fn as_parse_entry(&self) -> Result<info::NotionExportEntry> {
        let text = if self.extension == "html" {
            Some(self.file.read_text()?)
        } else {
            None
        };
        Ok(info::NotionExportEntry {
            filepath: self.path.clone(),
            name: self.name.clone(),
            extension: self.extension.clone(),
            year: export_year(self.file.times().modified_ms),
            text,
        })
    }
}

/// Walk the picked sources the way the reference's `processZips` does.
fn expand_source(ctx: &ImportContext, source: &SourceRoot) -> Vec<ExportEntry> {
    let mut out = Vec::new();
    for entry in &source.entries {
        match entry {
            SourceEntry::File(file) => expand_one_source_file(ctx, file, &mut out),
            SourceEntry::Folder(folder) => {
                // A picked folder behaves like an unzipped export: entries
                // sit under the picked folder; strip it the same way the
                // synthetic zip root is stripped.
                let mut inner: Vec<ExportEntry> = Vec::new();
                for file in folder.files() {
                    let rel = strip_picked_root(&file.fullpath, folder);
                    push_visible_entry(ctx, &file.fullpath, &rel, file.clone(), &mut inner);
                    if ctx.is_cancelled() {
                        return out;
                    }
                }
                out.extend(strip_export_root(inner));
            }
        }
    }
    out
}

/// A picked loose file: only zips expand (a loose HTML page is not a
/// Notion export shape the reference reads).
fn expand_one_source_file(ctx: &ImportContext, file: &SourceFile, out: &mut Vec<ExportEntry>) {
    if file.extension != "zip" {
        ctx.report_failed(&file.fullpath, Some("not a Notion export zip".to_string()));
        return;
    }
    let zip = match ZipSource::from_source(file) {
        Ok(zip) => zip,
        Err(err) => {
            ctx.report_failed_err(&file.fullpath, err);
            return;
        }
    };
    let entries = expand_zip(ctx, &file.fullpath, &Arc::new(zip), 0);
    if ctx.is_cancelled() {
        return;
    }
    out.extend(entries);
}

/// How many zips deep an export may nest inside the picked zip. Notion's
/// download wraps its `-Part-N.zip` files one level down; a user re-zipping
/// that adds one more. Unbounded recursion let a self-containing zip
/// recurse until the stack overflowed, holding every level's bytes.
pub(crate) const MAX_NESTED_ZIP_DEPTH: usize = 3;

/// Expand one archive's visible entries; root-level nested zips recurse
/// (attachments users attached to Notion pages stay attachments).
fn expand_zip(
    ctx: &ImportContext,
    zip_display: &str,
    zip: &Arc<ZipSource>,
    depth: usize,
) -> Vec<ExportEntry> {
    let names = zip.names();
    let visible: Vec<String> = names
        .into_iter()
        .filter(|name| !hidden_zip_path(name))
        .collect();
    let stripped = strip_root_prefix(&visible);

    let mut out = Vec::new();
    let mut nested_count = 0usize;
    const MAX_NESTED_ZIP_FANOUT: usize = 64;
    for (original, path) in stripped {
        let name = original.rsplit('/').next().unwrap_or(&original).to_string();
        let extension = entry_extension(&name);
        // Notion's own default is Markdown & CSV; this importer reads the
        // HTML export. Say which export it is and stop, rather than
        // letting the walk fail namelessly.
        if extension == "md" && get_notion_id(&name).is_some() {
            ctx.report_failed(zip_display, Some(MARKDOWN_EXPORT_REASON.to_string()));
            ctx.cancel();
            return out;
        }
        // Skip databases in CSV format (their rows arrive as HTML pages).
        if extension == "csv" && get_notion_id(&name).is_some() {
            continue;
        }
        // Skip summary files.
        if name == "index.html" {
            continue;
        }
        // Only recurse into zip files at the root of the parent zip.
        if extension == "zip" && parent_of(&path).is_none() {
            let nested_display = format!("{zip_display}/{original}");
            nested_count += 1;
            if depth >= MAX_NESTED_ZIP_DEPTH || nested_count > MAX_NESTED_ZIP_FANOUT {
                ctx.report_failed(
                    &nested_display,
                    Some(format!(
                        "nested zip limit exceeded (max depth {MAX_NESTED_ZIP_DEPTH}, max count {MAX_NESTED_ZIP_FANOUT}); not expanded"
                    )),
                );
                continue;
            }
            match zip.read_entry(&original) {
                Ok(bytes) => match ZipSource::open(bytes) {
                    Ok(nested) => out.extend(expand_zip(
                        ctx,
                        &nested_display,
                        &Arc::new(nested),
                        depth + 1,
                    )),
                    Err(err) => ctx.report_failed_err(&nested_display, err),
                },
                Err(err) => ctx.report_failed_err(&nested_display, err),
            }
            if ctx.is_cancelled() {
                return out;
            }
            continue;
        }
        let entry = SourceFile::new(
            format!("{zip_display}/{original}"),
            Arc::new(SharedZip {
                zip: Arc::clone(zip),
                entry: original.clone(),
            }),
        );
        out.push(ExportEntry {
            display: format!("{zip_display}/{original}"),
            path,
            name,
            extension,
            file: entry,
        });
    }
    out
}

/// Push one folder-walked file through the entry filters.
fn push_visible_entry(
    ctx: &ImportContext,
    display_prefix: &str,
    rel: &str,
    file: SourceFile,
    out: &mut Vec<ExportEntry>,
) {
    if hidden_zip_path(rel) {
        return;
    }
    let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
    let extension = entry_extension(&name);
    if extension == "md" && get_notion_id(&name).is_some() {
        ctx.report_failed(display_prefix, Some(MARKDOWN_EXPORT_REASON.to_string()));
        ctx.cancel();
        return;
    }
    if extension == "csv" && get_notion_id(&name).is_some() {
        return;
    }
    if name == "index.html" {
        return;
    }
    out.push(ExportEntry {
        display: file.fullpath.clone(),
        path: rel.to_string(),
        name,
        extension,
        file,
    });
}

/// The picked folder's own path is the container, not part of the export.
fn strip_picked_root(fullpath: &str, folder: &crate::model::SourceFolder) -> String {
    for prefix in [&folder.fullpath, &folder.name] {
        if prefix.is_empty() {
            continue;
        }
        if let Some(rest) = fullpath.strip_prefix(&format!("{prefix}/")) {
            return rest.to_string();
        }
    }
    fullpath.to_string()
}

fn entry_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[idx + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// macOS metadata and other hidden paths.
fn hidden_zip_path(path: &str) -> bool {
    let components: Vec<&str> = path.split('/').collect();
    components.iter().enumerate().any(|(i, component)| {
        component.starts_with('.') || (*component == "__MACOSX" && i + 1 < components.len())
    })
}

/// Notion nests the export inside the zip it hands you under a synthetic
/// `Export-<uuid>` folder; strip it when every entry lives inside.
fn strip_root_prefix(entries: &[String]) -> Vec<(String, String)> {
    if entries.is_empty() {
        return Vec::new();
    }
    let root = entries[0].split('/').next().unwrap_or("").to_string();
    let is_synthetic = {
        let rest = root.strip_prefix("Export-");
        let hex_groups = rest
            .map(|r| r.split('-').collect::<Vec<_>>())
            .unwrap_or_default();
        hex_groups.len() == 5
            && [8, 4, 4, 4, 12]
                .iter()
                .zip(&hex_groups)
                .all(|(&len, group)| {
                    group.len() == len && group.chars().all(|c| c.is_ascii_hexdigit())
                })
    };
    let prefix = format!("{root}/");
    let applies = is_synthetic && entries.iter().all(|e| e.starts_with(&prefix));
    entries
        .iter()
        .map(|original| {
            let path = if applies {
                original[prefix.len()..].to_string()
            } else {
                original.clone()
            };
            (original.clone(), path)
        })
        .collect()
}

/// Folder-walked entries also strip a synthetic `Export-<uuid>` root.
fn strip_export_root(entries: Vec<ExportEntry>) -> Vec<ExportEntry> {
    let paths: Vec<String> = entries.iter().map(|e| e.path.clone()).collect();
    let stripped = strip_root_prefix(&paths);
    entries
        .into_iter()
        .zip(stripped)
        .map(|(mut entry, (_, path))| {
            entry.path = path;
            entry
        })
        .collect()
}

/// Every path already in the vault, for collision planning.
fn vault_existing_paths(vault: &dyn VaultWriter) -> Vec<String> {
    const MAX_FOLDER_DEPTH: usize = 128;
    const MAX_PATHS: usize = 200_000;
    let mut out = Vec::new();
    let mut stack = vec![(String::new(), 0usize)];
    while let Some((prefix, depth)) = stack.pop() {
        for name in vault.list_dir(&prefix) {
            if out.len() >= MAX_PATHS {
                return out;
            }
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            if vault.is_folder(&path) {
                if depth < MAX_FOLDER_DEPTH {
                    stack.push((path.clone(), depth + 1));
                }
                out.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

fn import_page(
    ctx: &ImportContext,
    base: &ImporterBase,
    vault: &dyn VaultWriter,
    info: &NotionResolverInfo,
    entry: &ExportEntry,
    folder: &str,
    warned: &mut HashSet<String>,
) {
    let Some(id) = get_notion_id(&entry.name) else {
        ctx.report_failed(
            &entry.display,
            Some(format!("ids not found for {}", entry.path)),
        );
        return;
    };
    let Some(page) = info.page(&id) else {
        ctx.report_failed(
            &entry.display,
            Some(format!("file info not found for {}", entry.path)),
        );
        return;
    };

    ctx.status(format!("Importing {}", page.title));

    let text = match entry.file.read_text() {
        Ok(text) => text,
        Err(err) => {
            ctx.report_failed_err(&entry.display, err);
            return;
        }
    };
    let year = export_year(entry.file.times().modified_ms);
    // A database column that warns does so on every row; report it once.
    let column_scope = parent_of(&entry.path).unwrap_or_default();
    let mut on_warning = |message: &str, key: &str| {
        let column = format!("{column_scope}\n{key}");
        if warned.insert(column) {
            ctx.report_message(format!("{}: {}", entry.display, message));
        }
    };
    let markdown = match convert_html_to_markdown(info, &entry.path, &text, year, &mut on_warning) {
        Ok(markdown) => markdown,
        Err(err) => {
            if err.is_no_page_body() {
                ctx.report_skipped(&entry.display, Some(NO_PAGE_BODY_REASON.to_string()));
            } else {
                ctx.report_failed(&entry.display, Some(err.to_string()));
            }
            return;
        }
    };

    // The reference writes ctime into both fields, then overrides mtime
    // with a distinct edited time when one exists.
    let times = crate::time::FileTimes::from_millis(page.ctime_ms, page.mtime_ms.or(page.ctime_ms));
    let note = NoteWrite {
        source_id: Some(id.to_string()),
        times,
        template_variables: None,
    };
    if let Some(path) = &page.earlier_path {
        let written = base.write_planned_note(ctx, vault, &page.title, path, true, &markdown, note);
        report_note(ctx, entry, written);
        return;
    }
    let parent_path = format!(
        "{}/{}",
        folder,
        get_path_for_file(
            info,
            PathEntry {
                path: &page.path,
                parent_ids: &page.parent_ids,
            }
        )
    );
    let parent = match ensure_folder(vault, parent_path.trim_end_matches('/')) {
        Ok(parent) => parent,
        Err(err) => {
            ctx.report_failed_err(&entry.display, err);
            return;
        }
    };
    let written = base.write_note(ctx, vault, &parent, &page.title, &markdown, note);
    report_note(ctx, entry, written);
}

fn report_note(ctx: &ImportContext, entry: &ExportEntry, written: Result<NoteOutcome>) {
    match written {
        Ok(outcome) => {
            if outcome.written() {
                ctx.report_note_success(&entry.display);
            }
        }
        Err(err) => ctx.report_failed_err(&entry.display, err),
    }
}

/// Write one attachment; returns the vault path it landed at.
fn import_attachment(
    ctx: &ImportContext,
    base: &ImporterBase,
    vault: &dyn VaultWriter,
    info: &NotionResolverInfo,
    entry: &ExportEntry,
) -> Option<String> {
    let Some(attachment) = info.attachment(&entry.path) else {
        ctx.report_failed(
            &entry.display,
            Some(format!("attachment info not found for {}", entry.path)),
        );
        return None;
    };
    ctx.status(format!("Importing {}", entry.name));
    let data = match entry.file.read_bytes() {
        Ok(data) => data,
        Err(err) => {
            ctx.report_failed_err(&entry.display, err);
            return None;
        }
    };
    let parent = match ensure_folder(vault, attachment.target_parent_folder.trim_end_matches('/')) {
        Ok(parent) => parent,
        Err(err) => {
            ctx.report_failed_err(&entry.display, err);
            return None;
        }
    };
    match base.write_attachment(
        ctx,
        vault,
        &parent,
        &attachment.name_with_extension,
        &data,
        entry.file.times(),
    ) {
        Ok(landed) => landed,
        Err(err) => {
            ctx.report_failed_err(&entry.display, err);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryVaultWriter;

    const PAGE_ID: &str = "1590080aa5a3802488c2e857dea7aa7d";
    const CHILD_ID: &str = "1580080aa5a38194a9c0e77779ee82d5";
    const ROW_ID: &str = "15f0080aa5a380c6b16cfed449a03a8b";
    const ROOT: &str = "Export-950ad927-7171-4abf-9001-821e5310d286";

    fn page_html(title: &str, id: &str, body: &str) -> String {
        format!(
            "<html><head><meta charset=\"utf-8\"><title>{title}</title></head><body><article id=\"{id}\" class=\"page sans\"><header><h1 class=\"page-title\">{title}</h1></header><div class=\"page-body\">{body}</div></article></body></html>"
        )
    }

    fn run_import(
        root: SourceRoot,
        vault: &MemoryVaultWriter,
        opts: &ImportOptions,
    ) -> ImportContext {
        let ctx = ImportContext::new();
        NotionImporter
            .import(&ctx, &root, opts, vault)
            .expect("import runs");
        ctx
    }

    fn zip_root(entries: Vec<(String, Vec<u8>)>) -> SourceRoot {
        let bytes = crate::zipio::write_zip(&entries).unwrap();
        SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Export.zip",
            bytes,
        ))])
    }

    fn default_opts() -> ImportOptions {
        ImportOptions::default()
    }

    // -- markdown & CSV export rejection ------------------------------------

    #[test]
    fn a_markdown_export_is_named_as_one_rather_than_failing_namelessly() {
        // Notion's own default export wraps the real one in a second zip.
        let inner = crate::zipio::write_zip(&[
            (format!("{ROOT}/Page {PAGE_ID}.md"), b"# markdown".to_vec()),
            (format!("{ROOT}/index.html"), b"<html></html>".to_vec()),
        ])
        .unwrap();
        let bytes = crate::zipio::write_zip(&[(format!("{ROOT}-Part-1.zip"), inner)]).unwrap();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Notion.Test.Export.zip",
            bytes,
        ))]);

        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());

        let failed: Vec<_> = ctx
            .log()
            .into_iter()
            .filter(|e| e.reason.is_some())
            .collect();
        assert_eq!(failed.len(), 1, "{:?}", ctx.log());
        assert_eq!(
            failed[0].name,
            format!("Notion.Test.Export.zip/{ROOT}-Part-1.zip")
        );
        assert!(failed[0].reason.clone().unwrap().contains("Markdown & CSV"));
        assert!(ctx.is_cancelled(), "the second pass should not run");
        assert_eq!(
            vault.file_count(),
            0,
            "nothing in a Markdown export converts"
        );
    }

    #[test]
    fn the_repo_fixture_markdown_export_is_rejected() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/notion/Notion.Test.Export.zip");
        if !path.exists() {
            return;
        }
        let bytes = std::fs::read(&path).unwrap();
        let root = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
            "Notion.Test.Export.zip",
            bytes,
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());
        assert!(ctx.is_cancelled());
        assert_eq!(vault.file_count(), 0);
        let log = ctx.log();
        assert!(log
            .iter()
            .any(|e| e.name.ends_with("-Part-1.zip") && e.reason.is_some()));
    }

    // -- full HTML export ----------------------------------------------------

    /// A small export: parent page linking a child and an image, a child
    /// page, a CSV database sibling, an index, and a nested zip attachment.
    fn sample_export() -> SourceRoot {
        let parent_body = format!(
            "<p>Child: <a href=\"Parent%20{PAGE_ID}/Child%20{CHILD_ID}.html\">Child</a></p>\
             <figure><div class=\"source\"><a href=\"img.png\">img.png</a></div></figure>"
        );
        let child_body = "<p>Child body.</p>";
        zip_root(vec![
            (
                format!("{ROOT}/Parent {PAGE_ID}.html"),
                page_html("Parent", PAGE_ID, &parent_body).into_bytes(),
            ),
            (
                format!("{ROOT}/Parent {PAGE_ID}/Child {CHILD_ID}.html"),
                page_html("Child", CHILD_ID, child_body).into_bytes(),
            ),
            (
                format!("{ROOT}/Parent {PAGE_ID}/img.png"),
                vec![0x89, b'P', b'N', b'G'],
            ),
            (
                format!("{ROOT}/Habits {PAGE_ID}.csv"),
                b"Date,Ran\n@April 1, 2025,Yes\n".to_vec(),
            ),
            (
                format!("{ROOT}/index.html"),
                b"<html><body>summary</body></html>".to_vec(),
            ),
            (
                format!("{ROOT}/Nested {PAGE_ID}.zip"),
                crate::zipio::write_zip(&[("inner.txt".to_string(), b"z".to_vec())]).unwrap(),
            ),
        ])
    }

    #[test]
    fn html_export_roundtrip() {
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(sample_export(), &vault, &default_opts());

        let stats = ctx.stats();
        assert_eq!(stats.notes, 2, "{:?}", ctx.log());
        assert_eq!(stats.attachments, 2, "{:?}", ctx.log());
        assert_eq!(stats.failed, 0, "{:?}", ctx.log());
        assert_eq!(stats.skipped, 0, "{:?}", ctx.log());

        // UUIDs stripped, structure mirrored, in the Notion folder. The
        // parent page nests into its own folder (folder-note layout).
        assert!(
            vault.exists("Notion/Parent/Parent.md"),
            "{:?}",
            vault.snapshot()
        );
        assert!(vault.exists("Notion/Parent/Child.md"));
        // Assets land in the attachments folder and links embed them.
        assert!(vault.exists("Notion/Attachments/img.png"));
        // The nested zip expands; its pages/assets arrive as entries.
        assert!(vault.exists("Notion/Attachments/inner.txt"));
        let parent =
            String::from_utf8(vault.read_file("Notion/Parent/Parent.md").unwrap()).unwrap();
        assert!(parent.contains("[[Child]]"), "{parent}");
        assert!(parent.contains("![[img.png]]"), "{parent}");
        let child = String::from_utf8(vault.read_file("Notion/Parent/Child.md").unwrap()).unwrap();
        assert!(child.contains("Child body."), "{child}");
        // The CSV database sibling and the summary index are not imported.
        assert!(!vault.exists("Notion/Habits.md"));
        assert!(!vault.exists("Notion/index.md"));
        assert!(!vault
            .snapshot()
            .iter()
            .any(|(path, _)| path.ends_with(".csv")));
    }

    #[test]
    fn csv_rows_arrive_as_html_pages_with_property_frontmatter() {
        let row_body = "<p>Row body.</p>";
        let rows_html = format!(
            "<html><head><meta charset=\"utf-8\"><title>@April 1, 2025</title></head><body><article id=\"{ROW_ID}\" class=\"page sans\"><header><table class=\"properties\"><tbody><tr class=\"property-row property-row-date\"><th>Date</th><td><time>@April 1, 2025</time></td></tr><tr class=\"property-row property-row-checkbox\"><th>Ran today</th><td><div class=\"checkbox checkbox-on\"></div></td></tr><tr class=\"property-row property-row-select\"><th>Mood</th><td><span class=\"selected-value\">Good</span></td></tr></tbody></table></header><div class=\"page-body\">{row_body}</div></article></body></html>"
        );
        let root = zip_root(vec![
            (
                format!("{ROOT}/Habits 152bb52ee2b5804da922efa8c3194444.csv"),
                b"Date,Ran\n".to_vec(),
            ),
            (
                format!(
                    "{ROOT}/Habits 152bb52ee2b5804da922efa8c3194444/@April 1, 2025 {ROW_ID}.html"
                ),
                rows_html.into_bytes(),
            ),
        ]);
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());
        assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
        assert!(
            vault.exists("Notion/Habits/@April 1, 2025.md"),
            "{:?}",
            vault.snapshot()
        );
        let note =
            String::from_utf8(vault.read_file("Notion/Habits/@April 1, 2025.md").unwrap()).unwrap();
        assert!(note.contains("Date: 2025-04-01"), "{note}");
        assert!(note.contains("Ran today: true"), "{note}");
        assert!(note.contains("Mood: Good"), "{note}");
        assert!(note.contains("Row body."), "{note}");
        // The CSV itself is skipped.
        assert!(!vault
            .snapshot()
            .iter()
            .any(|(path, _)| path.ends_with(".csv")));
    }

    #[test]
    fn duplicate_titles_get_suffixed_and_the_second_import_suffixes_again() {
        let id2 = "2".repeat(32);
        let myitem_export = || {
            zip_root(vec![
                (
                    format!("{ROOT}/MYITEM {PAGE_ID}.html"),
                    page_html("MYITEM", PAGE_ID, "<p>one</p>").into_bytes(),
                ),
                (
                    format!("{ROOT}/MYITEM {id2}.html"),
                    page_html("MYITEM", &id2, "<p>two</p>").into_bytes(),
                ),
            ])
        };
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(myitem_export(), &vault, &default_opts());
        assert_eq!(ctx.stats().notes, 2);
        assert!(vault.exists("Notion/MYITEM.md"));
        assert!(vault.exists("Notion/MYITEM 1.md"));

        // A second import of the same export into the same vault suffixes
        // rather than colliding.
        let ctx2 = run_import(myitem_export(), &vault, &default_opts());
        assert_eq!(ctx2.stats().failed, 0, "{:?}", ctx2.log());
        assert!(vault.exists("Notion/MYITEM 2.md"), "{:?}", vault.snapshot());
        assert!(vault.exists("Notion/MYITEM 3.md"));
    }

    #[test]
    fn same_title_links_use_full_paths_when_ambiguous() {
        // A page titled like its sibling link target needs the full path.
        let id2 = "3".repeat(32);
        let target_body = "<p>target</p>";
        let linker_body = format!("<p>see <a href=\"Same%20{id2}.html\">Same</a></p>");
        let root = zip_root(vec![
            (
                format!("{ROOT}/FolderA/Same {PAGE_ID}.html"),
                page_html("Same", PAGE_ID, linker_body.as_str()).into_bytes(),
            ),
            (
                format!("{ROOT}/FolderB/Same {id2}.html"),
                page_html("Same", &id2, target_body).into_bytes(),
            ),
        ]);
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());
        assert_eq!(ctx.stats().notes, 2, "{:?}", ctx.log());
        let linker = String::from_utf8(vault.read_file("Notion/FolderA/Same.md").unwrap()).unwrap();
        // The title occurs twice in the export, so bare wikilinks need a
        // path to resolve.
        assert!(linker.contains("[[FolderB/Same|Same]]"), "{linker}");
    }

    #[test]
    fn pages_without_a_body_are_skipped_with_a_reason() {
        let root = zip_root(vec![(
            format!("{ROOT}/Cover {PAGE_ID}.html"),
            "<html><head><title>Cover</title></head><body><article id=\"coverpage\"></article></body></html>".to_string().into_bytes(),
        )]);
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());
        // No usable page id on the article: parse records nothing.
        assert_eq!(vault.file_count(), 0);
        assert_eq!(ctx.stats().skipped, 1, "{:?}", ctx.log());
    }

    #[test]
    fn attachment_locations_follow_the_option() {
        // `./` writes the asset beside the note; links stay bare names.
        let opts = ImportOptions {
            attachments_subfolder: Some("./".to_string()),
            ..Default::default()
        };
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(sample_export(), &vault, &opts);
        assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
        assert!(
            vault.exists("Notion/Parent/img.png"),
            "{:?}",
            vault.snapshot()
        );
        let parent =
            String::from_utf8(vault.read_file("Notion/Parent/Parent.md").unwrap()).unwrap();
        assert!(parent.contains("![[img.png]]"), "{parent}");
    }

    #[test]
    fn nested_parent_pages_become_folder_notes() {
        // Default `parentsInSubfolders`: a parent with children nests into
        // its own folder.
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(sample_export(), &vault, &default_opts());
        assert!(
            vault.exists("Notion/Parent/Child.md"),
            "{:?}",
            vault.snapshot()
        );
        // The parent page itself nests into its own folder (its id is the
        // folder its children live under — the folder-note layout).
        assert!(!vault.exists("Notion/Parent.md"));
        assert!(vault.exists("Notion/Parent/Parent.md"));
        let _ = ctx;
    }

    #[test]
    fn folder_source_imports_like_a_zip() {
        let folder_name = ROOT;
        let page = SourceFile::from_bytes(
            format!("{folder_name}/Solo {PAGE_ID}.html"),
            page_html("Solo", PAGE_ID, "<p>folder body</p>").into_bytes(),
        );
        let asset = SourceFile::from_bytes(
            format!("{folder_name}/Solo media/pic.png"),
            vec![0x89, b'P', b'N', b'G'],
        );
        let root = SourceRoot::new(vec![SourceEntry::Folder(crate::model::SourceFolder::new(
            folder_name,
            folder_name,
            vec![
                crate::model::SourceEntry::File(page),
                crate::model::SourceEntry::Folder(crate::model::SourceFolder::new(
                    "Solo media",
                    format!("{folder_name}/Solo media"),
                    vec![crate::model::SourceEntry::File(asset)],
                )),
            ],
        ))]);
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(root, &vault, &default_opts());
        assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
        assert_eq!(ctx.stats().attachments, 1, "{:?}", ctx.log());
        assert!(vault.exists("Notion/Solo.md"), "{:?}", vault.snapshot());
        assert!(vault.exists("Notion/Attachments/pic.png"));
        let note = String::from_utf8(vault.read_file("Notion/Solo.md").unwrap()).unwrap();
        assert!(note.contains("folder body"), "{note}");
    }

    #[test]
    fn progress_reports_cover_every_entry() {
        let vault = MemoryVaultWriter::new();
        let ctx = run_import(sample_export(), &vault, &default_opts());
        let stats = ctx.stats();
        assert!(stats.progress_total >= 4, "{stats:?}");
        assert_eq!(stats.progress_current, stats.progress_total);
    }

    #[test]
    fn cancellation_stops_the_write_pass() {
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        ctx.cancel();
        NotionImporter
            .import(&ctx, &sample_export(), &default_opts(), &vault)
            .unwrap();
        assert_eq!(vault.file_count(), 0);
    }

    #[test]
    fn registry_shape_is_untouched() {
        let importer = crate::formats::importer_for(FormatId::Notion);
        assert_eq!(importer.id(), FormatId::Notion);
        assert_eq!(importer.extensions(), &["zip"]);
        assert_eq!(importer.default_output_folder(), "Notion");
    }
}

#[cfg(test)]
#[path = "mod_hardening_tests.rs"]
mod hardening_tests;

#[cfg(test)]
#[path = "mod_regression_tests.rs"]
mod regression_tests;
