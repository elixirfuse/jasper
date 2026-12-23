//! Google Keep takeout archives (port of `keep-json.ts`).
//!
//! A Keep export is either a Takeout zip (note `.json` files plus their
//! media) or a set of loose note files picked alongside their attachments.
//! Media is written into the output folder first so a note's attachment
//! embeds can point at their final collision-free paths. Notes are named
//! after their export file name; Keep state (pinned, archived, trashed,
//! color, labels, tasks, attachments) becomes frontmatter tags.

mod convert;
mod html_keep;
mod models;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::base::{ImporterBase, NoteWrite};
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::time::FileTimes;
use crate::vault::VaultWriter;
use crate::zipio::ZipSource;
use std::collections::HashMap;

/// Ignored inside zips: html duplicates, an html summary, and a text file
/// with a labels summary.
const ZIP_IGNORED_EXTS: [&str; 2] = ["html", "txt"];

/// Media extensions accepted from a Keep export (the reference's
/// ATTACHMENT_EXTS).
const ATTACHMENT_EXTS: [&str; 23] = [
    "png", "webp", "jpg", "jpeg", "gif", "bmp", "svg", "avif", //
    "mp3", "wav", "m4a", "3gp", "flac", "ogg", "oga", "opus", //
    "mp4", "webm", "ogv", "mov", "mkv", "mpg", //
    "pdf",
];

/// Zips expanded inside the picked zip, at most. Takeout wraps its notes
/// one level deep at most; without a cap a self-containing zip (zip quine)
/// recursed until the stack overflowed.
const MAX_NESTED_ZIP_DEPTH: usize = 3;
/// Cumulative zip entry and decompressed-byte budgets across all nested
/// zips in one Keep import.
const MAX_TOTAL_ZIP_ENTRIES: usize = 100_000;
const MAX_TOTAL_ZIP_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_NESTED_ZIPS_TOTAL: usize = 64;

/// The resource forks macOS adds to a zip made in Finder, and keeps beside
/// files on foreign disks: `__MACOSX/` and `._name`, one for every file.
fn is_macos_metadata(file: &SourceFile) -> bool {
    file.name.starts_with("._") || file.fullpath.split('/').any(|part| part == "__MACOSX")
}

fn is_attachment_ext(extension: &str) -> bool {
    ATTACHMENT_EXTS.contains(&extension)
}

/// Importer for Google Keep.
pub struct KeepJsonImporter;

/// Per-run options read from `format_options["keep"]`.
struct KeepSettings {
    import_archived: bool,
    import_trashed: bool,
}

/// Per-run state: destination folder, settings, and the map from source
/// attachment names/paths to the vault paths they landed at.
struct KeepRun {
    base: ImporterBase,
    folder: String,
    settings: KeepSettings,
    attachment_paths: HashMap<String, String>,
    zip_entries_seen: usize,
    zip_bytes_seen: u64,
    nested_zips_expanded: usize,
}

impl FormatImporter for KeepJsonImporter {
    fn id(&self) -> FormatId {
        FormatId::KeepJson
    }

    fn extensions(&self) -> &'static [&'static str] {
        // BUNDLE_EXTS + NOTE_EXTS: a Takeout zip, or loose note files.
        &["zip", "json"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Google Keep"
    }

    fn description(&self) -> &'static str {
        "Google Keep takeout archives (zip takeout or loose .json notes)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let base = ImporterBase::new(FormatId::KeepJson, opts);
        let folder = base.resolve_output_folder(vault, Self.default_output_folder())?;
        let keep_options = opts.options_for("keep");
        let mut run = KeepRun {
            base,
            folder,
            settings: KeepSettings {
                import_archived: ImportOptions::bool_option(&keep_options, "importArchived", false),
                import_trashed: ImportOptions::bool_option(&keep_options, "importTrashed", false),
            },
            attachment_paths: HashMap::new(),
            zip_entries_seen: 0,
            zip_bytes_seen: 0,
            nested_zips_expanded: 0,
        };
        run.import(ctx, source, vault)
    }
}

impl KeepRun {
    fn import(
        &mut self,
        ctx: &ImportContext,
        source: &SourceRoot,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let mut files = source.files();
        files.retain(|file| !is_macos_metadata(file));

        // Attachments first, so note links can point at their final
        // collision-free paths.
        for file in &files {
            if ctx.should_stop() {
                return Ok(());
            }
            if !is_attachment_ext(&file.extension) {
                continue;
            }
            if let Err(err) = self.import_attachment(ctx, vault, file, false) {
                ctx.report_failed_err(&file.fullpath, err);
            }
        }

        for file in &files {
            if ctx.should_stop() {
                return Ok(());
            }
            if is_attachment_ext(&file.extension) {
                continue;
            }
            self.handle_file(ctx, vault, file, 0);
        }
        Ok(())
    }

    /// `zip_depth` counts the zips enclosing `file` (0 for a loose pick).
    fn handle_file(
        &mut self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        file: &SourceFile,
        zip_depth: usize,
    ) {
        let from_zip = zip_depth > 0;
        ctx.status(format!("Processing {}", file.name));
        match file.extension.as_str() {
            "zip"
                if zip_depth >= MAX_NESTED_ZIP_DEPTH
                    || (zip_depth > 0 && self.nested_zips_expanded >= MAX_NESTED_ZIPS_TOTAL) =>
            {
                ctx.report_skipped(
                    &file.fullpath,
                    Some(format!(
                        "nested zip limit exceeded (max depth {MAX_NESTED_ZIP_DEPTH}, max count {MAX_NESTED_ZIPS_TOTAL}); not expanded"
                    )),
                );
            }
            "zip" => {
                if zip_depth > 0 {
                    self.nested_zips_expanded += 1;
                }
                if let Err(err) = self.read_zip_entries(ctx, vault, file, zip_depth + 1) {
                    ctx.report_failed_err(&file.fullpath, err);
                }
            }
            "json" => {
                if let Err(err) = self.import_keep_note(ctx, vault, file, from_zip) {
                    ctx.report_failed_err(&file.fullpath, err);
                }
            }
            extension => {
                // Zip entries that are neither notes nor media are ignored
                // without mention (html/txt summaries, etc.). Loose picks of
                // the same summaries are also ignored; anything else picked
                // is worth a skip line.
                if !from_zip && !ZIP_IGNORED_EXTS.contains(&extension) {
                    ctx.report_skipped(&file.fullpath, None);
                }
            }
        }
    }

    fn record_zip_bytes(&mut self, len: usize) -> Result<()> {
        self.zip_bytes_seen = self.zip_bytes_seen.saturating_add(len as u64);
        if self.zip_bytes_seen > MAX_TOTAL_ZIP_BYTES {
            return Err(crate::error::ImportError::Other(
                "cumulative zip byte budget exceeded".into(),
            ));
        }
        Ok(())
    }

    fn read_zip_entries(
        &mut self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        file: &SourceFile,
        zip_depth: usize,
    ) -> Result<()> {
        let zip = ZipSource::from_source(file)?;
        let entries_folder = zip.to_source_folder(&file.name)?;
        let mut entries = entries_folder.files();
        self.zip_entries_seen = self.zip_entries_seen.saturating_add(entries.len());
        if self.zip_entries_seen > MAX_TOTAL_ZIP_ENTRIES {
            return Err(crate::error::ImportError::Other(
                "cumulative zip entry budget exceeded".into(),
            ));
        }
        entries.retain(|entry| !is_macos_metadata(entry));

        for entry in &entries {
            if ctx.should_stop() {
                return Ok(());
            }
            if !is_attachment_ext(&entry.extension) {
                continue;
            }
            if let Err(err) = self.import_attachment(ctx, vault, entry, true) {
                ctx.report_failed_err(&entry.fullpath, err);
            }
        }
        for entry in &entries {
            if ctx.should_stop() {
                return Ok(());
            }
            if is_attachment_ext(&entry.extension) {
                continue;
            }
            self.handle_file(ctx, vault, entry, zip_depth);
        }
        Ok(())
    }

    fn import_attachment(
        &mut self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        file: &SourceFile,
        from_zip: bool,
    ) -> Result<()> {
        ctx.status(format!("Importing attachment {}", file.name));
        let data = file.read_bytes()?;
        if from_zip {
            self.record_zip_bytes(data.len())?;
        }
        let placed = self.base.write_attachment(
            ctx,
            vault,
            &self.folder,
            &file.name,
            &data,
            file.times(),
        )?;
        if let Some(path) = placed {
            self.attachment_paths
                .insert(file.name.clone(), path.clone());
            self.attachment_paths.insert(file.fullpath.clone(), path);
        }
        Ok(())
    }

    fn import_keep_note(
        &mut self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        file: &SourceFile,
        from_zip: bool,
    ) -> Result<()> {
        ctx.status(format!("Importing note {}", file.basename));
        let content = file.read_text()?;
        if from_zip {
            self.record_zip_bytes(content.len())?;
        }
        let parsed: serde_json::Value = match serde_json::from_str(&content) {
            Ok(value) => value,
            Err(err) => {
                ctx.report_failed(
                    &file.fullpath,
                    Some(format!("not a Google Keep export: {err}")),
                );
                return Ok(());
            }
        };
        if !models::has_valid_keep_timestamps(&parsed) {
            ctx.report_failed(
                &file.fullpath,
                Some("not a Google Keep export: missing Keep timestamps".into()),
            );
            return Ok(());
        }
        let note = models::parse_keep_json(&parsed);
        if note.is_archived.unwrap_or(false) && !self.settings.import_archived {
            ctx.report_skipped(&file.fullpath, Some("note is archived".into()));
            return Ok(());
        }
        if note.is_trashed.unwrap_or(false) && !self.settings.import_trashed {
            ctx.report_skipped(&file.fullpath, Some("note is in the trash".into()));
            return Ok(());
        }

        let converted = convert::convert_keep_note(&note, &file.basename, false, &|source_path| {
            self.resolve_attachment(source_path)
        });
        let outcome = self.base.write_note(
            ctx,
            vault,
            &self.folder,
            &file.basename,
            &converted.content,
            NoteWrite {
                source_id: None,
                times: FileTimes::from_millis(Some(converted.ctime), Some(converted.mtime)),
                template_variables: Some(convert::keep_template_variables(&note)),
            },
        )?;
        if outcome.written() {
            ctx.report_note_success(&file.fullpath);
        }
        Ok(())
    }

    /// Map a note's attachment reference to the vault path the media landed
    /// at (by full source path, then by file name, then unchanged).
    fn resolve_attachment(&self, source_path: &str) -> String {
        if let Some(path) = self.attachment_paths.get(source_path) {
            return path.clone();
        }
        let basename = source_path.rsplit('/').next().unwrap_or(source_path);
        if let Some(path) = self.attachment_paths.get(basename) {
            return path.clone();
        }
        source_path.to_string()
    }
}

#[cfg(test)]
#[path = "keep_json/hostile_tests.rs"]
mod hostile_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::SourceEntry;
    use crate::vault::MemoryVaultWriter;
    use serde_json::{json, Value};
    use std::path::PathBuf;

    fn identity(path: &str) -> String {
        path.to_string()
    }

    fn fixture_path(rel: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/keep")
            .join(rel)
    }

    fn default_opts() -> ImportOptions {
        ImportOptions::default()
    }

    fn disk_entry(path: PathBuf) -> SourceEntry {
        SourceEntry::File(SourceFile::on_disk(path).expect("fixture file exists"))
    }

    fn bytes_entry(name: &str, bytes: Vec<u8>) -> SourceEntry {
        SourceEntry::File(SourceFile::from_bytes(name, bytes))
    }

    fn run_import(source: SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
        let ctx = ImportContext::new();
        let vault = MemoryVaultWriter::new();
        KeepJsonImporter
            .import(&ctx, &source, opts, &vault)
            .expect("import should not fail fatally");
        (ctx, vault)
    }

    // ------------------------------------------------------------------
    // Conversion fixtures (port of convert.test.ts's fixture loop)
    // ------------------------------------------------------------------

    #[test]
    fn there_are_fixtures_to_convert() {
        assert!(
            fixture_count() > 0,
            "expected .json notes under tests/fixtures/keep/notes"
        );
    }

    fn fixture_count() -> usize {
        note_fixtures().len()
    }

    fn note_fixtures() -> Vec<(PathBuf, String)> {
        let notes_dir = fixture_path("notes");
        let mut out: Vec<(PathBuf, String)> = std::fs::read_dir(&notes_dir)
            .expect("notes fixture dir")
            .filter_map(|entry| {
                let path = entry.ok()?.path();
                let name = path.file_name()?.to_str()?.to_string();
                (path.extension().and_then(|e| e.to_str()) == Some("json")).then_some((path, name))
            })
            .collect();
        out.sort_by(|a, b| a.1.cmp(&b.1));
        out
    }

    #[test]
    fn converts_every_recorded_note_fixture() {
        let expected_root = fixture_path("notes/expected");
        for (path, name) in note_fixtures() {
            let stem = name
                .strip_suffix(".json")
                .expect("json fixture")
                .to_string();
            let raw = std::fs::read_to_string(&path).expect("read fixture");
            let parsed: Value = serde_json::from_str(&raw).expect("fixture json parses");
            assert!(
                models::has_valid_keep_timestamps(&parsed),
                "fixture {name} should carry valid Keep timestamps"
            );
            let note = models::parse_keep_json(&parsed);
            let converted = convert::convert_keep_note(&note, &stem, false, &identity);

            let expected_dir = expected_root.join(&stem);
            let expected_files: Vec<PathBuf> = std::fs::read_dir(&expected_dir)
                .unwrap_or_else(|_| panic!("expected dir for {stem}"))
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
                .collect();
            assert_eq!(expected_files.len(), 1, "one recorded note for {stem}");
            let expected = std::fs::read_to_string(&expected_files[0]).expect("read expected");
            assert_eq!(converted.content, expected, "converted content for {name}");
        }
    }

    #[test]
    fn broken_and_invalid_files_are_reported_not_fatal() {
        let broken = SourceRoot::new(vec![disk_entry(fixture_path("broken-json-note.json"))]);
        let (ctx, vault) = run_import(broken, &default_opts());
        assert_eq!(ctx.stats().failed, 1, "broken json reports a failure");
        assert_eq!(vault.file_count(), 0);

        let invalid = SourceRoot::new(vec![disk_entry(fixture_path(
            "invalid-keep-json-note.json",
        ))]);
        let (ctx, vault) = run_import(invalid, &default_opts());
        assert_eq!(
            ctx.stats().failed,
            1,
            "missing userEdited timestamp reports a failure"
        );
        assert_eq!(vault.file_count(), 0);
    }

    // ------------------------------------------------------------------
    // Import flow
    // ------------------------------------------------------------------

    fn zip_note(title: &str, extra: Value) -> Vec<u8> {
        let mut value = json!({
            "title": title,
            "textContent": "Takeout body.",
            "createdTimestampUsec": 1690425909718000i64,
            "userEditedTimestampUsec": 1690864927360000i64,
        });
        if let (Some(obj), Some(extra)) = (value.as_object_mut(), extra.as_object()) {
            for (k, v) in extra {
                obj.insert(k.clone(), v.clone());
            }
        }
        serde_json::to_string(&value)
            .expect("note json")
            .into_bytes()
    }

    #[test]
    fn imports_a_takeout_zip_with_media_links() {
        let zip_bytes = crate::zipio::write_zip(&[
            (
                "Keep/Zip note.json".to_string(),
                zip_note(
                    "Zip note",
                    json!({
                        "isPinned": true,
                        "labels": [{ "name": "Recipes" }],
                        "attachments": [{ "filePath": "drawing.png", "mimetype": "image/png" }],
                    }),
                ),
            ),
            ("Keep/drawing.png".to_string(), b"png-bytes".to_vec()),
            (
                "Keep/summary.html".to_string(),
                b"<html>duplicate</html>".to_vec(),
            ),
            ("Keep/labels.txt".to_string(), b"Labels".to_vec()),
        ])
        .expect("zip");

        let source = SourceRoot::new(vec![bytes_entry("Takeout.zip", zip_bytes)]);
        let (ctx, vault) = run_import(source, &default_opts());

        let stats = ctx.stats();
        assert_eq!(stats.notes, 1);
        assert_eq!(stats.attachments, 1);
        assert_eq!(stats.skipped, 0);
        assert_eq!(stats.failed, 0);
        assert_eq!(vault.file_count(), 2, "note + attachment; html/txt ignored");

        let note =
            String::from_utf8(vault.read_file("Google Keep/Zip note.md").expect("note")).unwrap();
        assert!(
            note.contains("tags:\n  - Keep/Pinned\n  - Keep/Attachment\n  - Keep/Label/Recipes"),
            "{note}"
        );
        assert!(note.contains("Takeout body."), "{note}");
        assert!(note.contains("![[Google Keep/drawing.png]]"), "{note}");

        let media = vault.read_file("Google Keep/drawing.png").expect("media");
        assert_eq!(media, b"png-bytes");
    }

    #[test]
    fn macos_resource_forks_are_ignored() {
        let zip_bytes = crate::zipio::write_zip(&[
            ("Keep/n.json".to_string(), zip_note("n", json!({}))),
            ("Keep/abc.jpg".to_string(), b"jpg".to_vec()),
            ("__MACOSX/Keep/._abc.jpg".to_string(), b"fork".to_vec()),
            ("__MACOSX/Keep/._n.json".to_string(), b"fork".to_vec()),
            ("Keep/._abc.jpg".to_string(), b"fork".to_vec()),
        ])
        .expect("zip");
        let source = SourceRoot::new(vec![
            bytes_entry("Takeout.zip", zip_bytes),
            bytes_entry("._loose.json", b"fork".to_vec()),
            bytes_entry("._loose.png", b"fork".to_vec()),
        ]);
        let (ctx, vault) = run_import(source, &default_opts());
        assert_eq!(ctx.stats().failed, 0);
        assert_eq!(vault.file_count(), 2);
        assert!(vault.exists("Google Keep/n.md"));
        assert!(vault.exists("Google Keep/abc.jpg"));
    }

    #[test]
    fn imports_loose_json_notes() {
        let source = SourceRoot::new(vec![bytes_entry(
            "Loose note.json",
            zip_note("Loose note", json!({})),
        )]);
        let (ctx, vault) = run_import(source, &default_opts());
        assert_eq!(ctx.stats().notes, 1);
        assert!(vault.exists("Google Keep/Loose note.md"));
    }

    #[test]
    fn archived_and_trashed_notes_are_filtered_until_enabled() {
        let archived = SourceRoot::new(vec![bytes_entry(
            "Archived note.json",
            zip_note("Archived note", json!({ "isArchived": true })),
        )]);
        let (ctx, vault) = run_import(archived.clone(), &default_opts());
        assert_eq!(ctx.stats().skipped, 1);
        assert_eq!(vault.file_count(), 0);

        let opts = ImportOptions {
            format_options: serde_json::from_value(json!({ "keep": { "importArchived": true } }))
                .unwrap(),
            ..Default::default()
        };
        let (ctx, vault) = run_import(archived, &opts);
        assert_eq!(ctx.stats().notes, 1);
        let note =
            String::from_utf8(vault.read_file("Google Keep/Archived note.md").unwrap()).unwrap();
        assert!(note.contains("Keep/Archived"), "{note}");

        let trashed = SourceRoot::new(vec![bytes_entry(
            "Trashed note.json",
            zip_note("Trashed note", json!({ "isTrashed": true })),
        )]);
        let (ctx, vault) = run_import(trashed.clone(), &default_opts());
        assert_eq!(ctx.stats().skipped, 1);
        assert_eq!(vault.file_count(), 0);

        let opts = ImportOptions {
            format_options: serde_json::from_value(json!({ "keep": { "importTrashed": true } }))
                .unwrap(),
            ..Default::default()
        };
        let (ctx, vault) = run_import(trashed, &opts);
        assert_eq!(ctx.stats().notes, 1);
        let note =
            String::from_utf8(vault.read_file("Google Keep/Trashed note.md").unwrap()).unwrap();
        assert!(note.contains("Keep/Deleted"), "{note}");
    }

    #[test]
    fn same_named_notes_in_different_zip_folders_both_import() {
        let zip_bytes = crate::zipio::write_zip(&[
            ("Keep/a/Note.json".to_string(), zip_note("First", json!({}))),
            (
                "Keep/b/Note.json".to_string(),
                zip_note("Second", json!({})),
            ),
        ])
        .expect("zip");
        let source = SourceRoot::new(vec![bytes_entry("Takeout.zip", zip_bytes)]);
        let (_ctx, vault) = run_import(source, &default_opts());
        assert!(vault.exists("Google Keep/Note.md"));
        assert!(vault.exists("Google Keep/Note 1.md"));
    }

    #[test]
    fn unrelated_picked_files_are_reported_skipped() {
        let source = SourceRoot::new(vec![
            bytes_entry("photo.csv", b"a,b".to_vec()),
            bytes_entry("summary.html", b"<html/>".to_vec()),
        ]);
        let (ctx, vault) = run_import(source, &default_opts());
        assert_eq!(
            ctx.stats().skipped,
            1,
            "csv picked is reported; html ignored"
        );
        assert_eq!(vault.file_count(), 0);
    }

    // ------------------------------------------------------------------
    // Attachment placement (port of import.test.ts)
    // ------------------------------------------------------------------

    #[test]
    fn reimporting_an_unchanged_attachment_does_not_create_another_copy() {
        let source = SourceRoot::new(vec![bytes_entry("drawing.png", b"same bytes".to_vec())]);
        let vault = MemoryVaultWriter::new();
        let first_ctx = ImportContext::new();
        KeepJsonImporter
            .import(&first_ctx, &source, &default_opts(), &vault)
            .expect("first import");
        let second_ctx = ImportContext::new();
        KeepJsonImporter
            .import(&second_ctx, &source, &default_opts(), &vault)
            .expect("second import");
        assert_eq!(vault.file_count(), 1);
        assert_eq!(
            second_ctx.stats().attachments,
            0,
            "identical bytes are reused, not rewritten"
        );
    }

    #[test]
    fn same_named_attachments_with_different_bytes_remain_distinct() {
        let vault = MemoryVaultWriter::new();
        let first = SourceRoot::new(vec![bytes_entry("drawing.png", b"first".to_vec())]);
        let second = SourceRoot::new(vec![bytes_entry("drawing.png", b"second".to_vec())]);
        let first_ctx = ImportContext::new();
        KeepJsonImporter
            .import(&first_ctx, &first, &default_opts(), &vault)
            .expect("first import");
        let second_ctx = ImportContext::new();
        KeepJsonImporter
            .import(&second_ctx, &second, &default_opts(), &vault)
            .expect("second import");
        assert!(vault.exists("Google Keep/drawing.png"));
        assert!(vault.exists("Google Keep/drawing 1.png"));
    }
}
