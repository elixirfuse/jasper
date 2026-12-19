//! Bear `bear2bk` backup importer (port of the reference
//! `bear-bear2bk.ts`).
//!
//! A backup is a zip of textbundles: one markdown file, an `info.json` of
//! Bear's own metadata, and the note's assets. Notes keep their markdown
//! (converted by [`convert`]); archived and trashed notes land in
//! `archive`/`trash` subfolders with matching frontmatter, and
//! `bear://x-callback-url/open-note?id=...` deep links are rewritten to the
//! imported note names once every note's final name is known. An export
//! that instead carries an `Application Data/database.sqlite` (iPhone/iPad
//! Application Data) is read through [`appdata`] with its `Local Files`
//! attachment tree. Per-note failures are reported, never fatal.

pub mod convert;

#[cfg(feature = "sqlite")]
pub mod appdata;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::ImportOptions;
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
use crate::time::FileTimes;
use crate::vault::VaultWriter;

#[cfg(all(feature = "sqlite", feature = "zip"))]
use {
    crate::formats::base::{ImporterBase, NoteWrite},
    crate::model::SourceFile,
    crate::time::iso8601_from_unix_ms,
    crate::util,
    convert::{convert_bear_note, BearConversionOptions, BearTagPlacement},
    serde_json::Value,
    std::collections::{HashMap, HashSet},
};

/// Importer for Bear.
pub struct BearImporter;

/// What Bear recorded about one note (from `info.json` or the database).
#[derive(Debug, Clone, Default)]
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
pub(crate) struct BearNoteMetadata {
    id: Option<String>,
    ctime: Option<i64>,
    mtime: Option<i64>,
    archivedtime: Option<i64>,
    trashedtime: Option<i64>,
}

#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
impl BearNoteMetadata {
    fn times(&self) -> FileTimes {
        FileTimes::from_millis(self.ctime, self.mtime)
    }
}

/// One entry in the Bear-id -> note-name mapping used by the deep-link
/// rewrite pass.
#[derive(Debug, Clone)]
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
struct IdMappingEntry {
    filename: String,
    path: String,
    times: FileTimes,
    written: bool,
}

/// Per-run state shared by every backup of one import.
#[cfg(all(feature = "sqlite", feature = "zip"))]
struct BearRun<'a> {
    ctx: &'a ImportContext,
    base: ImporterBase,
    vault: &'a dyn VaultWriter,
    folder: String,
    attachments_folder: String,
    archive_folder: Option<String>,
    trash_folder: Option<String>,
    flatten_tags: bool,
    tags_as_properties: bool,
    attachment_map: HashMap<String, String>,
    used_attachment_paths: HashSet<String>,
    written_attachment_paths: HashSet<String>,
    id_mapping: Vec<(Option<String>, IdMappingEntry)>,
}

/// The extension filter and attachment placement options a run is built
/// from.
#[cfg(all(feature = "sqlite", feature = "zip"))]
struct RunOptions {
    flatten_tags: bool,
    tags_as_properties: bool,
    attachments_subfolder: Option<String>,
}

#[cfg(all(feature = "sqlite", feature = "zip"))]
impl RunOptions {
    fn from_import_options(opts: &ImportOptions) -> Self {
        let bear = opts.options_for("bear");
        Self {
            flatten_tags: ImportOptions::bool_option(&bear, "flattenTags", false),
            tags_as_properties: ImportOptions::bool_option(&bear, "tagsAsProperties", false),
            attachments_subfolder: opts.attachments_subfolder.clone(),
        }
    }
}

impl FormatImporter for BearImporter {
    fn id(&self) -> FormatId {
        FormatId::Bear
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["bear2bk", "zip"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Bear"
    }

    fn description(&self) -> &'static str {
        "Bear backups (.bear2bk) and iPhone/iPad Application Data exports."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        #[cfg(all(feature = "sqlite", feature = "zip"))]
        let result = self.run_import(ctx, source, opts, vault);
        #[cfg(not(all(feature = "sqlite", feature = "zip")))]
        let result = {
            let _ = (ctx, source, opts, vault);
            Err(crate::error::ImportError::Unsupported(
                "compiled without sqlite support".to_string(),
            ))
        };
        result
    }
}

impl BearImporter {
    #[cfg(all(feature = "sqlite", feature = "zip"))]
    fn run_import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        let run_options = RunOptions::from_import_options(opts);
        let files: Vec<&SourceFile> = source
            .files()
            .into_iter()
            .filter(|f| matches!(f.extension.as_str(), "bear2bk" | "zip"))
            .collect();

        let save_ids = ImportOptions::bool_option(&opts.options_for("bear"), "saveSourceId", true);
        let base = ImporterBase::new(FormatId::Bear, opts).with_source_ids("bear-id", save_ids);
        let folder = base.resolve_output_folder(vault, self.default_output_folder())?;
        let attachments_folder = match run_options.attachments_subfolder.as_deref() {
            Some(sub) if !sub.trim().is_empty() => {
                format!("{folder}/{}", util::sanitize_file_path(sub, &folder))
            }
            _ => folder.clone(),
        };
        vault.create_folder(&attachments_folder)?;

        let mut run = BearRun {
            ctx,
            base,
            vault,
            folder,
            attachments_folder,
            archive_folder: None,
            trash_folder: None,
            flatten_tags: run_options.flatten_tags,
            tags_as_properties: run_options.tags_as_properties,
            attachment_map: HashMap::new(),
            used_attachment_paths: HashSet::new(),
            written_attachment_paths: HashSet::new(),
            id_mapping: Vec::new(),
        };

        if files.is_empty() {
            ctx.report_message("no Bear backup files found in the selection");
            return Ok(());
        }

        for (index, file) in files.iter().enumerate() {
            if ctx.should_stop() {
                return Ok(());
            }
            ctx.status(format!("Processing {}", file.name));
            ctx.report_progress(index as u64, files.len() as u64);
            if let Err(err) = run.import_backup(file) {
                ctx.report_failed_err(&file.fullpath, err);
            }
        }

        ctx.status("Updating Bear note links");
        run.update_notes_links();
        Ok(())
    }
}

/// Which binary dependencies a backup needs.
#[cfg(all(feature = "sqlite", feature = "zip"))]
enum BackupKind {
    /// An `Application Data/database.sqlite` export.
    ApplicationData,
    /// A plain zip of textbundles.
    Textbundles,
}

#[cfg(all(feature = "sqlite", feature = "zip"))]
impl<'a> BearRun<'a> {
    fn tag_placement(&self) -> BearTagPlacement {
        if self.tags_as_properties {
            BearTagPlacement::Property
        } else {
            BearTagPlacement::Inline
        }
    }

    /// The folder a note lands in: `archive`/`trash` when its metadata says
    /// so (created lazily), the output folder otherwise.
    fn folder_for(&mut self, metadata: Option<&BearNoteMetadata>) -> Result<String> {
        if let Some(metadata) = metadata {
            if metadata.archivedtime.is_some() {
                if self.archive_folder.is_none() {
                    let path = self
                        .base
                        .ensure_folder(self.vault, &format!("{}/archive", self.folder))?;
                    self.archive_folder = Some(path);
                }
                return Ok(self.archive_folder.clone().unwrap_or_default());
            }
            if metadata.trashedtime.is_some() {
                if self.trash_folder.is_none() {
                    let path = self
                        .base
                        .ensure_folder(self.vault, &format!("{}/trash", self.folder))?;
                    self.trash_folder = Some(path);
                }
                return Ok(self.trash_folder.clone().unwrap_or_default());
            }
        }
        Ok(self.folder.clone())
    }

    /// A vault path for an attachment source path, stable across the whole
    /// run (the same source path always maps to the same destination, even
    /// before the file exists). Colons are stripped: they are illegal in
    /// vault paths.
    fn get_attachment_storage_path(&mut self, attachment_path: &str) -> Result<String> {
        let normalized = convert::normalize_path(attachment_path);
        if let Some(existing) = self.attachment_map.get(&normalized) {
            return Ok(existing.clone());
        }

        let folder = self.attachments_folder.clone();
        let used = &self.used_attachment_paths;
        let vault = self.vault;
        let base = &self.base;
        let name = crate::vault::base_name(&normalized).to_string();
        let name = util::available_file_name(&name, |candidate| {
            let full = if folder.is_empty() {
                candidate.to_string()
            } else {
                format!("{folder}/{candidate}")
            };
            base.is_taken(vault, &full) || used.contains(&full)
        });
        let stripped = name.replace(':', "");
        let output = if folder.is_empty() {
            stripped
        } else {
            format!("{folder}/{stripped}")
        };
        self.used_attachment_paths.insert(output.clone());
        self.attachment_map.insert(normalized, output.clone());
        Ok(output)
    }

    /// Merge archived/trashed/tags properties into a written note's
    /// frontmatter, restoring the note's times on the rewrite.
    fn apply_note_frontmatter(
        &self,
        path: &str,
        metadata: &BearNoteMetadata,
        tags: &[String],
    ) -> Result<()> {
        let current = String::from_utf8_lossy(&self.vault.read_file(path)?).to_string();
        let (mut frontmatter, body) = match util::parse_front_matter_block(&current) {
            Some((map, body)) => (map, body),
            // No frontmatter yet: the whole note is the body.
            None => (serde_json::Map::new(), current),
        };
        if let Some(archived) = metadata.archivedtime {
            frontmatter.insert(
                "archived".into(),
                Value::String(iso8601_from_unix_ms(archived)[..19].to_string()),
            );
        }
        if let Some(trashed) = metadata.trashedtime {
            frontmatter.insert(
                "trashed".into(),
                Value::String(iso8601_from_unix_ms(trashed)[..19].to_string()),
            );
        }
        if !tags.is_empty() {
            frontmatter.insert(
                "tags".into(),
                Value::Array(tags.iter().cloned().map(Value::String).collect()),
            );
        }
        let updated = format!("{}{}", util::serialize_front_matter(&frontmatter), body);
        self.vault
            .write_file(path, updated.as_bytes(), metadata.times())?;
        Ok(())
    }

    /// Write one converted note and record it in the id mapping (skipped
    /// notes stay as link targets without being rewritten).
    fn write_converted_note(
        &mut self,
        target_folder: &str,
        title: &str,
        converted: &convert::ConvertedBearNote,
        metadata: &BearNoteMetadata,
    ) -> Result<crate::formats::base::NoteOutcome> {
        let outcome = self.base.write_note(
            self.ctx,
            self.vault,
            target_folder,
            title,
            &converted.content,
            NoteWrite {
                source_id: metadata.id.clone(),
                times: metadata.times(),
                template_variables: None,
            },
        )?;
        let note_tags = if self.tags_as_properties {
            converted.tags.clone()
        } else {
            Vec::new()
        };
        if outcome.written() {
            if metadata.archivedtime.is_some()
                || metadata.trashedtime.is_some()
                || !note_tags.is_empty()
            {
                self.apply_note_frontmatter(outcome.path(), metadata, &note_tags)?;
            }
            self.ctx.report_note_success(title);
        }
        self.id_mapping.push((
            metadata.id.clone(),
            IdMappingEntry {
                filename: crate::vault::base_name(outcome.path()).to_string(),
                path: outcome.path().to_string(),
                times: metadata.times(),
                written: outcome.written(),
            },
        ));
        Ok(outcome)
    }

    /// Rewrite `bear://x-callback-url/open-note?id=...` deep links into the
    /// imported note names (unresolvable ids are left alone).
    fn update_notes_links(&mut self) {
        let mapping = self.id_mapping.clone();
        for (_, entry) in &mapping {
            if !entry.written {
                continue;
            }
            let Ok(bytes) = self.vault.read_file(&entry.path) else {
                continue;
            };
            let content = String::from_utf8_lossy(&bytes).to_string();
            let updated = replace_open_note_links(&content, &mapping);
            if updated != content {
                let _ = self
                    .vault
                    .write_file(&entry.path, updated.as_bytes(), entry.times);
            }
        }
    }

    fn import_backup(&mut self, file: &SourceFile) -> Result<()> {
        let mut archive = BearZipArchive::from_source(file)?;
        match detect_backup_kind(&archive) {
            BackupKind::ApplicationData => self.import_application_data(&mut archive),
            BackupKind::Textbundles => self.import_textbundles(&mut archive),
        }
    }

    fn import_textbundles(&mut self, archive: &mut BearZipArchive) -> Result<()> {
        let metadata_lookup = self.collect_metadata(archive)?;
        for index in 0..archive.entries.len() {
            if self.ctx.should_stop() {
                return Ok(());
            }
            let entry = archive.entries[index].clone();
            let entry_name = crate::vault::base_name(&entry.name).to_string();
            if entry_name == "info.json" || entry_name == "tags.json" || entry_name == "backup.json"
            {
                continue;
            }
            self.ctx.status(format!("Processing {}", entry.name));
            let result = if matches!(entry.extension.as_str(), "md" | "markdown") {
                self.import_textbundle_note(archive, index, &metadata_lookup)
            } else if entry.name.contains("/assets/") {
                self.import_textbundle_asset(archive, index, &metadata_lookup)
            } else {
                self.ctx
                    .report_skipped(&entry.name, Some("unknown file type".into()));
                Ok(())
            };
            if let Err(err) = result {
                self.ctx.report_failed_err(&entry.name, err);
            }
        }
        Ok(())
    }

    fn import_textbundle_note(
        &mut self,
        archive: &mut BearZipArchive,
        index: usize,
        metadata_lookup: &HashMap<String, BearNoteMetadata>,
    ) -> Result<()> {
        let entry = archive.entries[index].clone();
        let parent = match entry.name.rfind('/') {
            Some(idx) => entry.name[..idx].to_string(),
            None => String::new(),
        };
        // The note is named after its bundle, without the extension.
        let md_filename = match parent.rfind('/') {
            Some(idx) => parent[idx + 1..].to_string(),
            None => parent.clone(),
        };
        let md_filename = strip_last_extension(&md_filename);

        self.ctx.status(format!("Importing note {md_filename}"));
        let metadata = metadata_lookup.get(&parent).cloned().unwrap_or_default();
        // `index` is a position in `entries`; the zip index differs once a
        // directory entry precedes this one.
        let text = crate::encoding::decode_text(&archive.read(entry.index)?);
        let target_folder = self.folder_for(Some(&metadata))?;
        let flatten_tags = self.flatten_tags;
        let tag_placement = self.tag_placement();

        let storage = &mut *self;
        let converted = convert_bear_note(
            &text,
            BearConversionOptions {
                basename: &md_filename,
                parent: &parent,
                flatten_tags,
                tag_placement,
                resolve_asset: &mut |asset_path| storage.get_attachment_storage_path(asset_path),
            },
        )?;
        self.write_converted_note(&target_folder, &md_filename, &converted, &metadata)?;
        Ok(())
    }

    fn import_textbundle_asset(
        &mut self,
        archive: &mut BearZipArchive,
        index: usize,
        metadata_lookup: &HashMap<String, BearNoteMetadata>,
    ) -> Result<()> {
        let entry = archive.entries[index].clone();
        let note_parent = entry.name[..entry.name.find("/assets/").unwrap_or(0)].to_string();
        self.folder_for(metadata_lookup.get(&note_parent))?;
        self.ctx.status(format!(
            "Importing asset {}",
            crate::vault::base_name(&entry.name)
        ));
        let output_path = self.get_attachment_storage_path(&entry.name)?;
        if self.written_attachment_paths.contains(&output_path) {
            return Ok(());
        }
        let bytes = archive.read(entry.index)?;
        self.vault.write_file(&output_path, &bytes, entry.times())?;
        self.written_attachment_paths.insert(output_path);
        self.ctx.report_attachment_success(&entry.name);
        Ok(())
    }

    /// Read every `info.json` of the backup keyed by its bundle folder.
    fn collect_metadata(
        &mut self,
        archive: &mut BearZipArchive,
    ) -> Result<HashMap<String, BearNoteMetadata>> {
        let mut lookup = HashMap::new();
        let entries = archive.entries.clone();
        for entry in &entries {
            if self.ctx.should_stop() {
                return Ok(lookup);
            }
            if crate::vault::base_name(&entry.name) != "info.json" {
                continue;
            }
            let text = crate::encoding::decode_text(&archive.read(entry.index)?);
            let info: Value = serde_json::from_str(&text).map_err(|e| {
                crate::error::ImportError::invalid_data(format!(
                    "invalid info.json in {}: {e}",
                    entry.name
                ))
            })?;
            let bear = info.get("net.shinyfrog.bear").ok_or_else(|| {
                crate::error::ImportError::invalid_data(format!(
                    "info.json in {} has no Bear metadata",
                    entry.name
                ))
            })?;
            let date = |key: &str| -> Option<i64> {
                bear.get(key)
                    .and_then(Value::as_str)
                    .and_then(crate::time::unix_ms_from_iso8601)
            };
            let flag = |key: &str| bear.get(key).and_then(Value::as_i64) == Some(1);
            let parent = match entry.name.rfind('/') {
                Some(idx) => entry.name[..idx].to_string(),
                None => String::new(),
            };
            lookup.insert(
                parent,
                BearNoteMetadata {
                    id: bear
                        .get("uniqueIdentifier")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    ctime: date("creationDate"),
                    mtime: date("modificationDate"),
                    archivedtime: if flag("archived") {
                        date("archivedDate")
                    } else {
                        None
                    },
                    trashedtime: if flag("trashed") {
                        date("trashedDate")
                    } else {
                        None
                    },
                },
            );
        }
        Ok(lookup)
    }
}

/// Strip the last dot-extension of a name (`X.textbundle` -> `X`).
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
fn strip_last_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(idx) if idx > 0 => name[..idx].to_string(),
        _ => name.to_string(),
    }
}

/// Rewrite `bear://x-callback-url/open-note?id=<ID>` deep links against the
/// id mapping (port of `updateNotesLinks`).
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
fn replace_open_note_links(content: &str, mapping: &[(Option<String>, IdMappingEntry)]) -> String {
    const OPEN_NOTE: &str = "bear://x-callback-url/open-note?id=";
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    'outer: while let Some(pos) = rest.find(OPEN_NOTE) {
        out.push_str(&rest[..pos]);
        let after_prefix = pos + OPEN_NOTE.len();
        let id: String = rest[after_prefix..]
            .chars()
            .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == '-')
            .collect();
        if id.is_empty() {
            // Not a link the reference regex matches: keep it verbatim.
            out.push_str(&rest[pos..after_prefix]);
            rest = &rest[after_prefix..];
            continue 'outer;
        }
        let resolved = mapping
            .iter()
            .find(|(key, _)| key.as_deref() == Some(id.as_str()))
            .map(|(_, entry)| convert::encode_uri(&convert::compose_nfc(&entry.filename)));
        match resolved {
            // The whole URL is replaced by the imported note name.
            Some(filename) => out.push_str(&filename),
            None => out.push_str(&rest[pos..after_prefix + id.len()]),
        }
        rest = &rest[after_prefix + id.len()..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// Application Data import (needs sqlite + zip)
// ---------------------------------------------------------------------------

#[cfg(all(feature = "sqlite", feature = "zip"))]
impl<'a> BearRun<'a> {
    fn import_application_data(&mut self, archive: &mut BearZipArchive) -> Result<()> {
        use appdata::{
            application_attachment_key, prepare_bear_application_markdown,
            read_bear_application_database_with_wal,
        };

        // `entry.index` is the zip index; a position in `entries` is not,
        // since directory entries are skipped when listing.
        let (db_index, db_name) = archive
            .entries
            .iter()
            .find(|entry| is_application_database(&entry.name))
            .map(|entry| (entry.index, entry.name.clone()))
            .ok_or_else(|| {
                crate::error::ImportError::invalid_data(
                    "no Application Data/database.sqlite in the export",
                )
            })?;
        // The sibling write-ahead log holds notes not yet checkpointed.
        // Matched case-insensitively, like the database itself.
        let wal_name = format!("{db_name}-wal");
        let wal_entry = archive
            .entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(&wal_name))
            .map(|entry| (entry.index, entry.name.clone()));
        // An unreadable log (over the entry cap, corrupt) must not cost the
        // whole export: import what the main file holds and report the log.
        let wal = wal_entry.and_then(|(index, name)| match archive.read(index) {
            Ok(bytes) => Some(bytes),
            Err(err) => {
                self.ctx.report_failed(
                    name,
                    Some(format!(
                        "{err}; notes not yet saved to the main database are missing"
                    )),
                );
                None
            }
        });
        let notes =
            read_bear_application_database_with_wal(&archive.read(db_index)?, wal.as_deref())?;

        // `Local Files` entries are matched by their last two path
        // components (`<attachment id>/<file name>`).
        let mut attachment_entries: HashMap<String, usize> = HashMap::new();
        for (index, entry) in archive.entries.iter().enumerate() {
            let parts: Vec<&str> = entry.name.split('/').collect();
            if parts.len() < 2 || !entry.name.to_lowercase().contains("/local files/") {
                continue;
            }
            let key = convert::compose_nfc(&format!(
                "{}/{}",
                parts[parts.len() - 2],
                parts[parts.len() - 1]
            ))
            .to_lowercase();
            attachment_entries.insert(key, index);
        }

        for note in notes {
            if self.ctx.should_stop() {
                return Ok(());
            }
            let display_name = if note.title.is_empty() {
                note.id.clone()
            } else {
                note.title.clone()
            };
            if note.encrypted {
                self.ctx
                    .report_skipped(display_name, Some("the note is encrypted".into()));
                continue;
            }

            let metadata = BearNoteMetadata {
                id: Some(note.id.clone()),
                ctime: note.ctime,
                mtime: note.mtime,
                archivedtime: note.archivedtime,
                trashedtime: note.trashedtime,
            };
            let target_folder = match self.folder_for(Some(&metadata)) {
                Ok(folder) => folder,
                Err(err) => {
                    self.ctx.report_failed_err(&display_name, err);
                    continue;
                }
            };
            let title = util::sanitize_file_name(&note.title, &target_folder);
            let parent = format!("{}.textbundle", note.id);
            let prepared = prepare_bear_application_markdown(&note);
            let mut attachment_paths: HashMap<String, String> = HashMap::new();
            let flatten_tags = self.flatten_tags;
            let tag_placement = self.tag_placement();

            let converted = {
                let attachments = &prepared.assets;
                let entries = &attachment_entries;
                let archive_ref = &*archive;
                let storage = &mut *self;
                let paths = &mut attachment_paths;
                convert_bear_note(
                    &prepared.content,
                    BearConversionOptions {
                        basename: &note.title,
                        parent: &parent,
                        flatten_tags,
                        tag_placement,
                        resolve_asset: &mut |asset_path| -> Result<String> {
                            let normalized = convert::normalize_path(asset_path);
                            let Some(attachment) = attachments.get(&normalized) else {
                                // Not a known attachment: keep the path the
                                // note itself named, minus the bundle parent.
                                let parent_prefix = convert::normalize_path(&parent);
                                let parent_prefix = if parent_prefix.is_empty() {
                                    parent_prefix
                                } else {
                                    format!("{parent_prefix}/")
                                };
                                return Ok(normalized
                                    .strip_prefix(&parent_prefix)
                                    .unwrap_or(&normalized)
                                    .to_string());
                            };
                            let key = application_attachment_key(attachment);
                            let Some(index) = entries.get(&key) else {
                                return Ok(attachment.filename.clone());
                            };
                            let output_path = storage
                                .get_attachment_storage_path(&archive_ref.entries[*index].name)?;
                            paths.insert(key, output_path.clone());
                            Ok(output_path)
                        },
                    },
                )
            };
            let converted = match converted {
                Ok(converted) => converted,
                Err(err) => {
                    self.ctx.report_failed_err(&display_name, err);
                    continue;
                }
            };

            self.ctx.status(format!("Importing note {title}"));
            if let Err(err) =
                self.write_converted_note(&target_folder, &title, &converted, &metadata)
            {
                self.ctx.report_failed_err(&display_name, err);
                continue;
            }

            for attachment in &note.attachments {
                if self.ctx.should_stop() {
                    return Ok(());
                }
                let key = application_attachment_key(attachment);
                let Some(index) = attachment_entries.get(&key) else {
                    self.ctx.report_skipped(
                        format!("{}/{}", attachment.id, attachment.filename),
                        Some("the attachment is missing from the export".into()),
                    );
                    continue;
                };
                let entry = archive.entries[*index].clone();
                let result = (|| -> Result<()> {
                    self.ctx.status(format!(
                        "Importing asset {}",
                        crate::vault::base_name(&entry.name)
                    ));
                    let output_path = match attachment_paths.get(&key) {
                        Some(path) => path.clone(),
                        None => self.get_attachment_storage_path(&entry.name)?,
                    };
                    if self.written_attachment_paths.contains(&output_path) {
                        return Ok(());
                    }
                    let bytes = archive.read(entry.index)?;
                    self.vault.write_file(&output_path, &bytes, entry.times())?;
                    self.written_attachment_paths.insert(output_path);
                    self.ctx.report_attachment_success(&entry.name);
                    Ok(())
                })();
                if let Err(err) = result {
                    self.ctx.report_failed_err(&entry.name, err);
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(feature = "sqlite", feature = "zip"))]
fn is_application_database(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "application data/database.sqlite"
        || lower.ends_with("/application data/database.sqlite")
}

#[cfg(all(feature = "sqlite", feature = "zip"))]
fn detect_backup_kind(archive: &BearZipArchive) -> BackupKind {
    if archive
        .entries
        .iter()
        .any(|entry| is_application_database(&entry.name))
    {
        BackupKind::ApplicationData
    } else {
        BackupKind::Textbundles
    }
}

// ---------------------------------------------------------------------------
// Zip access (needs zip)
// ---------------------------------------------------------------------------

#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
#[derive(Debug, Clone)]
struct ZipEntryInfo {
    /// Archive path, normalized (forward slashes, no `./` prefix).
    name: String,
    /// Lowercased extension without the dot.
    extension: String,
    index: usize,
    mtime_ms: Option<i64>,
}

#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
impl ZipEntryInfo {
    fn times(&self) -> FileTimes {
        FileTimes::from_millis(None, self.mtime_ms)
    }
}

/// Largest decompressed size accepted for one entry of a Bear backup.
/// Attachments (video, PDF) can be large, but not this large.
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
const MAX_BEAR_ENTRY_BYTES: u64 = 512 * 1024 * 1024;

#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
struct BearZipArchive {
    archive: zip::ZipArchive<Box<dyn crate::model::ReadSeek>>,
    entries: Vec<ZipEntryInfo>,
}

#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
impl BearZipArchive {
    fn open(bytes: Vec<u8>) -> Result<Self> {
        Self::open_reader(Box::new(std::io::Cursor::new(bytes)))
    }

    /// Open a picked backup; a file on disk is streamed, not loaded whole,
    /// so a backup past the in-memory source cap still imports.
    fn from_source(file: &SourceFile) -> Result<Self> {
        match file.open_seekable() {
            Some(reader) => Self::open_reader(reader?),
            None => Self::open(file.read_bytes()?),
        }
    }

    fn open_reader(reader: Box<dyn crate::model::ReadSeek>) -> Result<Self> {
        let mut archive = zip::ZipArchive::new(reader)
            .map_err(|e| crate::error::ImportError::Archive(format!("could not open zip: {e}")))?;
        const MAX_BEAR_ENTRIES: usize = 100_000;
        if archive.len() > MAX_BEAR_ENTRIES {
            return Err(crate::error::ImportError::Archive(format!(
                "Bear zip archive has more than {MAX_BEAR_ENTRIES} entries"
            )));
        }
        let mut entries = Vec::new();
        for index in 0..archive.len() {
            let file = archive
                .by_index_raw(index)
                .map_err(|e| crate::error::ImportError::Archive(e.to_string()))?;
            if file.is_dir() {
                continue;
            }
            let name = file
                .name()
                .map(|n| crate::zipio::normalize_entry_name(&n))
                .map_err(|e| crate::error::ImportError::Archive(e.to_string()))?;
            if name.is_empty() {
                continue;
            }
            let extension = match name.rfind('.') {
                Some(idx) if idx > 0 => name[idx + 1..].to_ascii_lowercase(),
                _ => String::new(),
            };
            entries.push(ZipEntryInfo {
                name,
                extension,
                index,
                mtime_ms: file.last_modified().and_then(zip_datetime_to_unix_ms),
            });
        }
        Ok(Self { archive, entries })
    }

    fn read(&mut self, index: usize) -> Result<Vec<u8>> {
        self.read_capped(index, MAX_BEAR_ENTRY_BYTES)
    }

    /// Read one entry, refusing to inflate more than `cap` bytes. This
    /// path bypasses `zipio`, so it carries its own decompression-bomb cap;
    /// the header's declared size is untrusted, so it only seeds capacity.
    fn read_capped(&mut self, index: usize, cap: u64) -> Result<Vec<u8>> {
        let file = self
            .archive
            .by_index(index)
            .map_err(|e| crate::error::ImportError::Archive(e.to_string()))?;
        let name = file.name().map(|n| n.to_string()).unwrap_or_default();
        let mut out = Vec::with_capacity(file.size().min(cap).min(1 << 20) as usize);
        // One byte past the cap tells "exactly cap" from "over cap".
        std::io::Read::read_to_end(&mut std::io::Read::take(file, cap + 1), &mut out)?;
        if out.len() as u64 > cap {
            return Err(crate::error::ImportError::Archive(format!(
                "zip entry {name:?} inflates past {cap} bytes"
            )));
        }
        Ok(out)
    }
}

/// Zip DOS timestamps carry no timezone; treat them as UTC for the
/// modification-time restore.
#[cfg(all(feature = "zip", any(feature = "sqlite", test)))]
fn zip_datetime_to_unix_ms(dt: zip::DateTime) -> Option<i64> {
    fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
        let y = if m <= 2 { y - 1 } else { y };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = (m + 9) % 12;
        let doy = (153 * mp + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146097 + doe - 719_468
    }
    let (year, month, day) = (dt.year() as i64, dt.month() as i64, dt.day() as i64);
    let secs = days_from_civil(year, month, day) * 86_400
        + dt.hour() as i64 * 3_600
        + dt.minute() as i64 * 60
        + dt.second() as i64;
    Some(secs * 1000)
}

#[cfg(all(test, feature = "zip", feature = "sqlite"))]
#[path = "hostile_tests.rs"]
mod hostile_tests;
#[cfg(all(test, feature = "zip", feature = "sqlite"))]
#[path = "tests.rs"]
mod tests;
