//! TextBundle / TextPack bundles (port of `textbundle.ts` + its
//! `textbundle/convert.ts` helper).
//!
//! A bundle is a folder with one markdown file (`text.md` / `.markdown`),
//! an `info.json` declaring the content type, and an `assets/` folder.
//! Three source shapes are handled: a picked `.textbundle` folder, a
//! picked `.textpack`/`.zip` file that IS a bundle, and a zip archive
//! containing several bundles (grouped by their `.textbundle` folder).
//! The bundle note keeps its markdown verbatim except that asset embeds
//! (`![](assets/x)`) are rewritten to wikilink embeds pointing at the
//! import's attachments folder, and other asset links follow an asset that
//! had to take another name; the assets themselves are copied there so the
//! links resolve.

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::html::links::percent_decode;
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
use crate::options::ImportOptions;
use crate::scan::ForwardFind;
use crate::vault::VaultWriter;
use crate::zipio::ZipSource;
use serde_json::Value;
use std::collections::HashMap;

/// The content type a bundle must declare (or omit) to import.
const MARKDOWN_TYPE: &str = "net.daringfireball.markdown";
/// The head of an asset link's destination.
const ASSET_PREFIX: &str = "assets/";
/// The folder suffix bundles are grouped by inside archives.
const BUNDLE_SUFFIX: &str = ".textbundle";

/// Importer for TextBundle / TextPack.
pub struct TextbundleImporter;

/// Per-run wiring shared by the import steps below.
struct BundleRun<'a> {
    ctx: &'a ImportContext,
    base: &'a ImporterBase,
    folder: &'a str,
    assets_folder: &'a str,
    vault: &'a dyn VaultWriter,
}

/// One file of a bundle, positioned relative to its container.
struct BundleEntry<'a> {
    /// Last path segment.
    name: &'a str,
    /// Directory of the file inside its container (empty at the root).
    parent: String,
    file: &'a SourceFile,
}

impl<'a> BundleEntry<'a> {
    fn from_file(file: &'a SourceFile, rel_path: &str) -> Self {
        let parent = match rel_path.rfind('/') {
            Some(idx) => rel_path[..idx].to_string(),
            None => String::new(),
        };
        Self {
            name: &file.name,
            parent,
            file,
        }
    }
}

/// Whether `info.json` declares (or omits) a markdown content type.
/// `None` when the manifest does not parse.
pub(crate) fn is_markdown_bundle(info_json: &str) -> Option<bool> {
    let parsed: Value = serde_json::from_str(info_json).ok()?;
    Some(match &parsed {
        Value::Object(map) => {
            !map.contains_key("type")
                || map.get("type").and_then(Value::as_str) == Some(MARKDOWN_TYPE)
        }
        // A non-object manifest has no `type` to reject.
        _ => true,
    })
}

/// The note name for a bundle: the container name with its `.textbundle`
/// suffix stripped (the reference's `/.textbundle$/` — one leading
/// character plus the literal suffix).
pub(crate) fn bundle_note_name(bundle_name: &str) -> String {
    let chars = bundle_name.chars().count();
    if bundle_name.ends_with("textbundle") && chars >= 11 {
        bundle_name.chars().take(chars - 11).collect()
    } else {
        bundle_name.to_string()
    }
}

/// Rewrite `![](assets/x)` embeds to `![[<folder>/x]]` wikilink embeds.
/// Links with a text keep it and their syntax. Links into anywhere other
/// than `assets/` are left alone.
#[cfg(test)]
pub(crate) fn convert_textbundle_note(md_content: &str, assets_folder_path: &str) -> String {
    convert_textbundle_note_with(md_content, assets_folder_path, &HashMap::new())
}

/// [`convert_textbundle_note`], pointing a link at the vault path its
/// asset was actually written to when that differs (`written`: asset
/// name to vault path).
fn convert_textbundle_note_with(
    md_content: &str,
    assets_folder_path: &str,
    written: &HashMap<String, String>,
) -> String {
    let prefix = if !assets_folder_path.is_empty() && assets_folder_path != "/" {
        format!("{assets_folder_path}/")
    } else {
        String::new()
    };

    let mut out = String::with_capacity(md_content.len());
    // Memoized, so repeated openers without a closer stay linear.
    let mut paren = ForwardFind::new(")");
    let mut angle = ForwardFind::new(">");
    let mut line_end = ForwardFind::new("\n");
    let mut copied = 0usize;
    let mut at = 0usize;
    while let Some(found) = md_content[at..].find("](") {
        let bracket = at + found;
        at = bracket + 2;
        let angled = md_content[at..].starts_with('<');
        let start = at + usize::from(angled);
        if !md_content[start..].starts_with(ASSET_PREFIX) {
            continue;
        }
        let closer = if angled { &mut angle } else { &mut paren };
        let Some(end) = closer.find(md_content, start) else {
            continue;
        };
        if line_end
            .find(md_content, start)
            .is_some_and(|eol| eol < end)
            || (angled && !md_content[end + 1..].starts_with(')'))
        {
            continue;
        }

        // As written first: a file name can hold a literal `%20`.
        let target = &md_content[start + ASSET_PREFIX.len()..end];
        let decoded = percent_decode(target);
        let landed = written.get(target).or_else(|| written.get(&decoded));
        let after = end + if angled { 2 } else { 1 };
        if md_content[copied..bracket].ends_with("![") {
            out.push_str(&md_content[copied..bracket - 2]);
            match landed {
                Some(path) => out.push_str(&format!("![[{path}]]")),
                None => out.push_str(&format!("![[{prefix}{decoded}]]")),
            }
            copied = after;
        } else if let Some(path) = landed.filter(|path| **path != format!("{prefix}{decoded}")) {
            // Another bundle's asset has the name this link says.
            out.push_str(&md_content[copied..bracket]);
            out.push_str(&format!("](<{}>)", path.replace('%', "%25")));
            copied = after;
        }
        at = after;
    }
    out.push_str(&md_content[copied..]);
    out
}

/// Whether an extension is a bundle's markdown note.
fn is_note_extension(extension: &str) -> bool {
    matches!(extension, "md" | "markdown")
}

/// Group a zip's files by the `.textbundle` folder each belongs to,
/// skipping macOS resource-fork (`._*`) and `__MACOSX` entries. Returns
/// `(bundle name, entries)` in first-appearance order.
fn group_files_by_textbundle<'a>(
    zip_name: &str,
    files: &[&'a SourceFile],
) -> Vec<(String, Vec<BundleEntry<'a>>)> {
    let prefix = format!("{zip_name}/");
    let mut buckets: Vec<(String, Vec<BundleEntry<'a>>)> = Vec::new();
    // Bucket position by bundle name: a linear search per file made a zip
    // of many one-file bundles quadratic (30,000 took seconds).
    let mut positions: HashMap<String, usize> = HashMap::new();
    for file in files {
        let Some(path) = file.fullpath.strip_prefix(&prefix) else {
            continue;
        };
        if path.starts_with("._") || path.starts_with("__MACOSX") {
            continue;
        }
        let Some(idx) = path.find(BUNDLE_SUFFIX) else {
            continue;
        };
        let bundle = format!("{}{BUNDLE_SUFFIX}", &path[..idx]);
        let after = &path[idx + BUNDLE_SUFFIX.len()..];
        let rest: String = after.chars().skip(1).collect();
        if rest.starts_with("._") {
            continue;
        }

        let entry = BundleEntry::from_file(file, &rest);
        match positions.get(&bundle) {
            Some(&at) => buckets[at].1.push(entry),
            None => {
                positions.insert(bundle.clone(), buckets.len());
                buckets.push((bundle, vec![entry]));
            }
        }
    }
    buckets
}

/// The files of an archive that is one bundle itself, with `text.md` at its
/// root or under its only top folder, and the bundle's name. macOS noise
/// does not count.
fn single_bundle<'a>(
    archive: &SourceFile,
    files: &[&'a SourceFile],
) -> Option<(String, Vec<BundleEntry<'a>>)> {
    let container = format!("{}/", archive.name);
    let files: Vec<(&SourceFile, &str)> = files
        .iter()
        .filter_map(|file| Some((*file, file.fullpath.strip_prefix(&container)?)))
        .filter(|(file, path)| !path.starts_with("__MACOSX") && !file.name.starts_with("._"))
        .collect();
    let has_text = |root: &str| {
        files.iter().any(|(_, path)| {
            path.strip_prefix(root)
                .is_some_and(|rest| matches!(rest, "text.md" | "text.markdown"))
        })
    };
    let (name, root) = if has_text("") {
        (archive.basename.as_str(), "")
    } else {
        let first = files.first()?.1;
        let (name, _) = first.split_once('/')?;
        let root = &first[..=name.len()];
        if !has_text(root) || !files.iter().all(|(_, path)| path.starts_with(root)) {
            return None;
        }
        (name, root)
    };
    let entries = files
        .iter()
        .map(|(file, path)| BundleEntry::from_file(file, &path[root.len()..]))
        .collect();
    Some((name.to_string(), entries))
}

/// Collect the files of a picked `.textbundle` folder: its own files,
/// plus everything under an `assets` folder child.
fn collect_folder_bundle(folder: &SourceFolder) -> Vec<BundleEntry<'_>> {
    let mut out = Vec::new();
    for entry in &folder.children {
        match entry {
            SourceEntry::File(file) => {
                out.push(BundleEntry::from_file(file, &file.name));
            }
            SourceEntry::Folder(sub) => {
                if sub.name == "assets" {
                    for file in sub.files() {
                        out.push(BundleEntry::from_file(file, &file.name));
                    }
                }
            }
        }
    }
    out
}

impl FormatImporter for TextbundleImporter {
    fn id(&self) -> FormatId {
        FormatId::Textbundle
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["textbundle", "textpack", "zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Textbundle"
    }

    fn description(&self) -> &'static str {
        "TextBundle / TextPack bundles (.textbundle folders, .textpack and zip archives)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let base = ImporterBase::new(FormatId::Textbundle, opts);
        let folder = base.resolve_output_folder(vault, Self.default_output_folder())?;
        let assets_folder = format!("{folder}/assets");
        vault.create_folder(&assets_folder)?;
        let run = BundleRun {
            ctx,
            base: &base,
            folder: &folder,
            assets_folder: &assets_folder,
            vault,
        };

        for entry in &source.entries {
            if ctx.should_stop() {
                return Ok(());
            }
            match entry {
                SourceEntry::Folder(picked) => {
                    let entries = collect_folder_bundle(picked);
                    if let Err(err) = run.process(&picked.name, &entries) {
                        ctx.report_failed_err(&picked.name, err);
                    }
                }
                SourceEntry::File(file) => match file.extension.as_str() {
                    "textpack" => {
                        // A textpack is one bundle.
                        if let Err(err) = run.import_archive(file, false) {
                            ctx.report_failed_err(&file.fullpath, err);
                        }
                    }
                    "zip" => {
                        if let Err(err) = run.import_archive(file, true) {
                            ctx.report_failed_err(&file.fullpath, err);
                        }
                    }
                    "textbundle" => {
                        // macOS pickers expose .textbundle directories as
                        // files; hosts hand them over as folders, so a plain
                        // file here cannot be read as a bundle.
                        ctx.report_skipped(
                            &file.fullpath,
                            Some("the bundle folder could not be read as a folder".into()),
                        );
                    }
                    _ => {
                        ctx.report_skipped(&file.fullpath, None);
                    }
                },
            }
        }
        Ok(())
    }
}

impl BundleRun<'_> {
    /// Expand an archive file and import its bundle(s). A `.textpack`
    /// holds a single bundle; a generic zip may hold several, grouped by
    /// their `.textbundle` folders, or be one itself.
    fn import_archive(&self, file: &SourceFile, group: bool) -> Result<()> {
        let zip = ZipSource::from_source(file)?;
        let archive_folder = zip.to_source_folder(&file.name)?;
        let files = archive_folder.files();

        if !group {
            let container_prefix = format!("{}/", file.name);
            let entries: Vec<BundleEntry> = files
                .iter()
                .map(|f| {
                    let rel = f
                        .fullpath
                        .strip_prefix(&container_prefix)
                        .unwrap_or(&f.name);
                    BundleEntry::from_file(f, rel)
                })
                .collect();
            // The name for a note at the archive's root.
            return self.process(&file.basename, &entries);
        }

        let mut bundles = group_files_by_textbundle(&file.name, &files);
        if bundles.is_empty() {
            bundles.extend(single_bundle(file, &files));
        }
        if bundles.is_empty() {
            self.ctx.report_failed(
                &file.fullpath,
                Some("no TextBundle found in the archive".into()),
            );
        }
        for (bundle_name, entries) in bundles {
            if self.ctx.should_stop() {
                return Ok(());
            }
            if let Err(err) = self.process(&bundle_name, &entries) {
                self.ctx.report_failed_err(&bundle_name, err);
            }
        }
        Ok(())
    }

    /// Import one bundle: check its manifest, write its note, copy its
    /// assets.
    fn process(&self, bundle_name: &str, entries: &[BundleEntry]) -> Result<()> {
        // First look for the info.json and check the bundle holds markdown.
        let info = entries.iter().find(|entry| entry.name == "info.json");
        if let Some(info) = info {
            let manifest = info.file.read_text()?;
            match is_markdown_bundle(&manifest) {
                None => {
                    self.ctx
                        .report_failed(bundle_name, Some("info.json is not valid JSON".into()));
                    return Ok(());
                }
                Some(false) => {
                    self.ctx
                        .report_skipped(bundle_name, Some("the bundle is not markdown".into()));
                    return Ok(());
                }
                Some(true) => {}
            }
        }

        // Assets go first so the note links where each one actually
        // landed: all bundles share one attachments folder, and a second
        // bundle's `img.png` gets a sibling name there, which the note
        // used to miss (it showed the first bundle's image).
        let mut written: HashMap<String, String> = HashMap::new();
        for entry in entries {
            if self.ctx.should_stop() {
                return Ok(());
            }
            if entry.name.starts_with("._") || is_note_extension(&entry.file.extension) {
                continue;
            }
            if entry.file.fullpath.contains("assets/") {
                // Per entry, as the reference does: `?` here dropped the
                // bundle's note over one unreadable or unwritable asset.
                match self.import_asset(entry) {
                    Ok(Some(path)) => {
                        written.insert(entry.name.to_string(), path);
                    }
                    Ok(None) => {}
                    Err(err) => self.ctx.report_failed_err(entry.name, err),
                }
            }
        }

        for entry in entries {
            if self.ctx.should_stop() {
                return Ok(());
            }
            if entry.name.starts_with("._") {
                // Hidden system files: not worth a skip line.
                continue;
            }

            match entry.file.extension.as_str() {
                "md" | "markdown" => {
                    let md_filename = bundle_note_name(if entry.parent.is_empty() {
                        bundle_name
                    } else {
                        &entry.parent
                    });
                    let md_content = entry.file.read_text()?;
                    let converted =
                        convert_textbundle_note_with(&md_content, self.assets_folder, &written);
                    let outcome = self.base.write_note(
                        self.ctx,
                        self.vault,
                        self.folder,
                        &md_filename,
                        &converted,
                        NoteWrite {
                            source_id: None,
                            times: entry.file.times(),
                            template_variables: None,
                        },
                    )?;
                    if outcome.written() {
                        self.ctx.report_note_success(&md_filename);
                    }
                }
                // Imported in the pass above.
                _ if entry.file.fullpath.contains("assets/") => {}
                _ if entry.name != "info.json" => {
                    self.ctx
                        .report_skipped(entry.name, Some("not markdown or media".into()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Copy one asset file into the attachments folder, under the same
    /// path the note's rewritten links point at.
    /// Returns the vault path written (or shared), `None` when skipped.
    fn import_asset(&self, entry: &BundleEntry) -> Result<Option<String>> {
        let data = entry.file.read_bytes()?;
        self.base.write_attachment(
            self.ctx,
            self.vault,
            self.assets_folder,
            entry.name,
            &data,
            entry.file.times(),
        )
    }
}

#[cfg(test)]
#[path = "textbundle_tests.rs"]
mod tests;
