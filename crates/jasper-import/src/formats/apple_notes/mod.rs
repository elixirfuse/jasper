//! The local Apple Notes database (port of the reference `apple-notes.ts`
//! and its `apple-notes/` conversion helpers).
//!
//! The source is a picked `NoteStore.sqlite` (the Core Data store under
//! `Library/Group Containers/group.com.apple.notes`): notes, folders and
//! attachments are rows of `ZICCLOUDSYNCINGOBJECT` typed by the
//! `z_primarykey` entity table, and note bodies are gzipped protobufs in
//! `ZICNOTEDATA.ZDATA` (decoded with a bounded protobuf reader; see
//! [`proto`]).
//!
//! The run imports every non-smart folder's notes into
//! `<output>/<Account>/<Folder>` (multiple accounts nest under their
//! account; the default folder's notes land directly in the output folder),
//! writes attachments (media, drawings, scans) as files with embed links,
//! renders tables and scans from their CRDT mergeable data, and reports
//! password-protected notes as skipped. Options live under
//! `format_options["apple-notes"]`.
//!
//! Requires the `sqlite` feature; without it the importer reports
//! `Unsupported`.

#[cfg(feature = "sqlite")]
mod db;
#[cfg(feature = "sqlite")]
mod gzip;
#[cfg(feature = "sqlite")]
mod note;
#[cfg(feature = "sqlite")]
mod proto;
#[cfg(feature = "sqlite")]
mod scan;
#[cfg(feature = "sqlite")]
mod table;

#[cfg(feature = "sqlite")]
mod text;

#[cfg(all(test, feature = "sqlite"))]
#[path = "dataloss_tests.rs"]
mod dataloss_tests;
#[cfg(all(test, feature = "sqlite"))]
#[path = "hostile_tests.rs"]
mod hostile_tests;
#[cfg(all(test, feature = "sqlite"))]
mod store;
#[cfg(all(test, feature = "sqlite"))]
#[path = "apple_notes_tests.rs"]
mod tests;

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::{FormatId, FormatImporter};
use crate::model::SourceRoot;
use crate::options::ImportOptions;
use crate::vault::VaultWriter;

/// The key under [`ImportOptions::format_options`] this format reads.
#[cfg(feature = "sqlite")]
const OPTIONS_KEY: &str = "apple-notes";

/// The database file inside the notes data folder.
#[cfg(feature = "sqlite")]
const NOTE_DB: &str = "NoteStore.sqlite";

/// Smart folders (ZFOLDERTYPE) hold saved searches, not notes.
#[cfg(feature = "sqlite")]
const SMART_FOLDER_TYPE: i64 = 3;

/// Frontmatter property a `saveSourceId` run stamps onto each note.
#[cfg(feature = "sqlite")]
const ID_PROPERTY: &str = "apple-notes-id";

/// Skip reason for a note the database marks password-protected.
#[cfg(feature = "sqlite")]
const PROTECTED_REASON: &str = "it is password protected";

/// Skip reason for an attachment still living only in the cloud.
#[cfg(feature = "sqlite")]
const NOT_DOWNLOADED_REASON: &str =
    "it has not been downloaded from the cloud - open the note in Apple Notes to fetch it";

/// Importer for the local Apple Notes database.
pub struct AppleNotesImporter;

impl FormatImporter for AppleNotesImporter {
    fn id(&self) -> FormatId {
        FormatId::AppleNotes
    }

    fn extensions(&self) -> &'static [&'static str] {
        &["sqlite", "store"]
    }

    fn default_output_folder(&self) -> &'static str {
        "Apple Notes"
    }

    fn description(&self) -> &'static str {
        "The local Apple Notes database (NoteStore.sqlite)."
    }

    fn import(
        &self,
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        #[cfg(feature = "sqlite")]
        {
            run::run_import(ctx, source, opts, vault)
        }
        #[cfg(not(feature = "sqlite"))]
        {
            let _ = (ctx, source, opts, vault);
            Err(crate::error::ImportError::Unsupported(
                "compiled without sqlite support".to_string(),
            ))
        }
    }
}

/// Per-run toggles read from `format_options["apple-notes"]`.
#[cfg(feature = "sqlite")]
struct AppleNotesOptions {
    /// Drop the note's first line (Apple's title line) from the body.
    omit_first_line: bool,
    /// Attach a drawing's handwriting transcription as a callout.
    include_handwriting: bool,
    /// Spell soft returns as hard breaks (two trailing spaces).
    strict_line_breaks: bool,
    /// Stamp `apple-notes-id` frontmatter onto each note.
    save_source_id: bool,
    /// Restrict the import to these folder primary keys (all non-smart
    /// folders when absent).
    folders: Option<Vec<i64>>,
}

#[cfg(feature = "sqlite")]
impl AppleNotesOptions {
    fn from(opts: &ImportOptions) -> Self {
        let map = opts.options_for(OPTIONS_KEY);
        let folders = map
            .get("folders")
            .and_then(|v| v.as_array())
            .map(|list| list.iter().filter_map(|v| v.as_i64()).collect::<Vec<i64>>())
            .filter(|list| !list.is_empty());
        Self {
            omit_first_line: ImportOptions::bool_option(&map, "omitFirstLine", true),
            include_handwriting: ImportOptions::bool_option(&map, "includeHandwriting", false),
            strict_line_breaks: ImportOptions::bool_option(&map, "strictLineBreaks", false),
            // The reference stamps ids unless the user turns it off.
            save_source_id: ImportOptions::bool_option(&map, "saveSourceId", true),
            folders,
        }
    }
}

/// Merge the `apple-notes-id` provenance key into the frontmatter: the
/// first key of an existing block, or a fresh block.
#[cfg(feature = "sqlite")]
fn apply_source_id(content: &str, source_id: &str) -> String {
    let quoted = quote_yaml_scalar(source_id);
    if is_frontmatter_block(content) {
        let mut out = String::with_capacity(content.len() + quoted.len() + 24);
        out.push_str("---\n");
        out.push_str(ID_PROPERTY);
        out.push_str(": ");
        out.push_str(&quoted);
        out.push('\n');
        out.push_str(&content[4..]);
        return out;
    }
    format!("---\n{ID_PROPERTY}: {quoted}\n---\n") + content
}

/// Whether the content opens with a closed `---` YAML block (a bare `---`
/// line that never closes is a horizontal rule, not frontmatter).
#[cfg(feature = "sqlite")]
fn is_frontmatter_block(content: &str) -> bool {
    let Some(rest) = content.strip_prefix("---\n") else {
        return false;
    };
    rest.split('\n')
        .any(|line| line.trim_end_matches('\r') == "---")
}

#[cfg(feature = "sqlite")]
fn quote_yaml_scalar(value: &str) -> String {
    let needs_quoting = value.contains(": ")
        || value.ends_with(':')
        || value.starts_with('"')
        || value.starts_with('#')
        || value.contains('\n')
        || value.contains('\r');
    if needs_quoting {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('"');
        for c in value.chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                _ => out.push(c),
            }
        }
        out.push('"');
        out
    } else {
        value.to_string()
    }
}

#[cfg(feature = "sqlite")]
mod run {
    use super::db::{describe_db_error, NotesDb, TempDb};
    use crate::context::ImportContext;
    use crate::error::{ImportError, Result};
    use crate::formats::FormatId;
    use crate::model::SourceRoot;
    use crate::options::{DuplicateHandling, ImportOptions};
    use crate::vault::VaultWriter;

    use super::note::{note_name, uti, NoteContext, NoteConverter};
    use super::proto::decode_document;
    use super::text;
    use super::{
        apply_source_id, AppleNotesOptions, NOTE_DB, NOT_DOWNLOADED_REASON, PROTECTED_REASON,
        SMART_FOLDER_TYPE,
    };
    use crate::formats::base::ImporterBase;
    use crate::model::SourceFile;
    use crate::time::FileTimes;
    use crate::util;
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    /// One resolved account.
    struct Account {
        name: String,
        uuid: String,
    }

    /// Everything one attachment copy needs before reading its bytes.
    struct AttachmentPlan {
        source_path: String,
        out_name: String,
        out_ext: String,
        creation: Option<f64>,
        modification: Option<f64>,
        note: Option<i64>,
        never_downloaded: bool,
    }

    /// How many notes may be converted nested inside each other through
    /// internal links before further link targets are only planned (path
    /// claimed) and converted later. Unbounded nesting let a hostile chain
    /// of linked notes overflow the stack, an uncatchable abort.
    const MAX_INLINE_NOTE_DEPTH: usize = 8;

    /// Deepest folder parent chain followed before giving up.
    const MAX_FOLDER_DEPTH: usize = 64;

    /// A note whose path was planned for a link but whose conversion was
    /// deferred past [`MAX_INLINE_NOTE_DEPTH`].
    struct DeferredNote {
        title: String,
        target_path: String,
        on_disk: bool,
        times: FileTimes,
        variables: serde_json::Map<String, serde_json::Value>,
        identifier: String,
        converter: NoteConverter,
    }

    /// One import run over one notes database.
    pub(super) struct Run<'a> {
        ctx: &'a ImportContext,
        base: &'a ImporterBase,
        vault: &'a dyn VaultWriter,
        duplicates: DuplicateHandling,
        opts: AppleNotesOptions,
        folder: String,
        attachments_folder: String,
        db: NotesDb,
        sources: Vec<(String, Arc<SourceFile>)>,
        resolved_accounts: HashMap<i64, Account>,
        resolved_folders: HashMap<i64, String>,
        owners: HashMap<i64, i64>,
        resolved_notes: HashMap<i64, String>,
        resolved_attachments: HashMap<i64, String>,
        /// Paths claimed this run, lowercased: `Foo.md` and `foo.md` are
        /// one file on macOS and Windows (same rule as `base::claim_key`).
        planned_paths: HashSet<String>,
        /// Current nesting of `import_note` calls through internal links.
        note_depth: usize,
        deferred_notes: Vec<DeferredNote>,
        multi_account: bool,
        note_count: u64,
        parsed_notes: u64,
    }

    pub(super) fn run_import(
        ctx: &ImportContext,
        source: &SourceRoot,
        opts: &ImportOptions,
        vault: &dyn VaultWriter,
    ) -> Result<()> {
        // The exact store name wins over listing order: a stray `.db` or
        // `.sqlite` beside NoteStore.sqlite was otherwise opened instead.
        let files = source.files();
        let db_file = files
            .iter()
            .find(|f| f.name == NOTE_DB)
            .or_else(|| {
                files
                    .iter()
                    .find(|f| matches!(f.extension.as_str(), "sqlite" | "store" | "db"))
            })
            .copied()
            .ok_or_else(|| {
                ImportError::invalid_data(format!(
                    "no Apple Notes database ({NOTE_DB}) in the picked source"
                ))
            })?;

        let options = AppleNotesOptions::from(opts);
        let base =
            ImporterBase::new(FormatId::AppleNotes, opts).with_source_ids(super::ID_PROPERTY, true);
        let folder = base.resolve_output_folder(vault, "Apple Notes")?;
        let attachments_folder = match opts.attachments_subfolder.as_deref() {
            Some(sub) if !sub.trim().is_empty() => {
                format!("{folder}/{}", util::sanitize_file_path(sub, &folder))
            }
            _ => format!("{folder}/Attachments"),
        };
        vault.create_folder(&attachments_folder)?;

        // The sibling write-ahead log holds edits not yet checkpointed.
        let wal_path = format!("{}-wal", db_file.fullpath);
        let wal = source
            .files()
            .into_iter()
            .find(|f| f.fullpath == wal_path)
            .map(|f| f.read_bytes())
            .transpose()?;
        let temp = TempDb::from_bytes(&db_file.read_bytes()?, wal.as_deref())
            .map_err(|e| ImportError::Database(describe_db_error(&e)))?;
        let db = NotesDb::open(&temp.path())
            .map_err(|e| ImportError::Database(describe_db_error(&e)))?;

        let mut run = Run {
            ctx,
            base: &base,
            vault,
            duplicates: opts.duplicates,
            opts: options,
            attachments_folder,
            db,
            sources: source
                .files()
                .into_iter()
                .map(|f| (f.fullpath.clone(), Arc::new(f.clone())))
                .collect(),
            resolved_accounts: HashMap::new(),
            resolved_folders: HashMap::new(),
            owners: HashMap::new(),
            resolved_notes: HashMap::new(),
            resolved_attachments: HashMap::new(),
            planned_paths: HashSet::new(),
            note_depth: 0,
            deferred_notes: Vec::new(),
            multi_account: false,
            note_count: 0,
            parsed_notes: 0,
            folder,
        };

        run.import_accounts()?;
        run.import_folders()?;
        run.import_notes()?;
        Ok(())
    }

    /// Whether `existing` is `name`, or `name` with the number `unique_path`
    /// adds to a taken one.
    fn is_name_of(existing: &str, name: &str) -> bool {
        existing.strip_prefix(name).is_some_and(|rest| {
            rest.is_empty()
                || rest.strip_prefix(' ').is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                })
        })
    }

    impl<'a> Run<'a> {
        fn import_accounts(&mut self) -> Result<()> {
            let ent = self.db.account_ent()?;
            for row in self.db.accounts(ent)? {
                self.resolved_accounts.insert(
                    row.pk,
                    Account {
                        name: row.name,
                        uuid: row.identifier,
                    },
                );
            }
            self.multi_account = self.resolved_accounts.len() > 1;
            Ok(())
        }

        fn import_folders(&mut self) -> Result<()> {
            let ent = self.db.folder_ent()?;
            let folders = self.db.folders(ent)?;
            let mut candidates: Vec<i64> = folders
                .iter()
                .filter(|f| f.folder_type != SMART_FOLDER_TYPE)
                .map(|f| f.pk)
                .collect();
            if let Some(selected) = &self.opts.folders {
                candidates.retain(|pk| selected.contains(pk));
            }
            for pk in candidates {
                if self.ctx.should_stop() {
                    return Ok(());
                }
                if let Err(err) = self.resolve_folder(pk, ent) {
                    let title = folders
                        .iter()
                        .find(|f| f.pk == pk)
                        .map(|f| f.title.clone())
                        .unwrap_or_else(|| format!("Folder {pk}"));
                    self.ctx.report_failed_err(&title, err);
                }
            }
            Ok(())
        }

        /// Resolve a folder (and its parents) into a vault subfolder.
        /// Returns `None` for smart folders and rows that do not resolve.
        fn resolve_folder(&mut self, id: i64, ent: i64) -> Result<Option<String>> {
            self.resolve_folder_at(id, ent, 0)
        }

        fn resolve_folder_at(&mut self, id: i64, ent: i64, depth: usize) -> Result<Option<String>> {
            if let Some(existing) = self.resolved_folders.get(&id) {
                return Ok(Some(existing.clone()));
            }
            // ZPARENT comes from the database: a row naming itself (or a
            // longer loop) recursed until the stack overflowed. Real folder
            // nesting is shallow, so a cap catches cycles and absurd chains.
            if depth > MAX_FOLDER_DEPTH {
                return Err(ImportError::invalid_data(
                    "folder parents nest too deeply or form a cycle",
                ));
            }
            let Some(row) = self.db.folder_row(id, ent)? else {
                return Ok(None);
            };
            if row.folder_type == SMART_FOLDER_TYPE {
                return Ok(None);
            }

            let mut prefix = if let Some(parent) = row.parent {
                match self.resolve_folder_at(parent, ent, depth + 1)? {
                    Some(parent_path) => format!("{parent_path}/"),
                    None => return Ok(None),
                }
            } else if self.multi_account {
                let account = self
                    .resolved_accounts
                    .get(&row.owner)
                    .map(|a| a.name.clone())
                    .unwrap_or_default();
                format!(
                    "{}/{}/",
                    self.folder,
                    util::sanitize_file_name(&account, &self.folder)
                )
            } else {
                format!("{}/", self.folder)
            };

            // Notes in the default folder are placed in the main directory.
            if !row.identifier.starts_with("DefaultFolder") {
                prefix.push_str(&util::sanitize_file_name(&row.title, &self.folder));
            }
            let resolved = self.base.ensure_folder(self.vault, &prefix)?;
            self.resolved_folders.insert(id, resolved.clone());
            self.owners.insert(id, row.owner);
            Ok(Some(resolved))
        }

        fn import_notes(&mut self) -> Result<()> {
            let ent = self.db.note_ent()?;
            let folder_ent = self.db.folder_ent()?;
            let mut folder_pks: Vec<i64> = self.resolved_folders.keys().copied().collect();
            if folder_pks.is_empty() {
                // No selectable folder resolved: fall back to every
                // non-smart folder in the database.
                folder_pks = self
                    .db
                    .folders(folder_ent)?
                    .into_iter()
                    .filter(|f| f.folder_type != SMART_FOLDER_TYPE)
                    .map(|f| f.pk)
                    .collect();
            }
            if let Some(selected) = &self.opts.folders {
                folder_pks.retain(|pk| selected.contains(pk));
            }
            let notes = self.db.note_summaries(ent, &folder_pks)?;
            self.note_count = notes.len() as u64;

            for (pk, title, _) in notes {
                if self.ctx.should_stop() {
                    return Ok(());
                }
                if let Err(err) = self.import_note(pk, ent) {
                    self.ctx.report_failed_err(&title, err);
                }
            }
            // Finishing a deferred note can defer more; the loop ends because
            // every note is planned (and so deferred) at most once.
            while let Some(deferred) = self.deferred_notes.pop() {
                if self.ctx.should_stop() {
                    return Ok(());
                }
                let title = deferred.title.clone();
                if let Err(err) = self.finish_note(deferred) {
                    self.ctx.report_failed_err(&title, err);
                }
            }
            Ok(())
        }

        /// Import one note. Returns its vault path (also when the write was
        /// skipped as a duplicate) so note-to-note links can resolve.
        fn import_note(&mut self, pk: i64, ent: i64) -> Result<Option<String>> {
            if let Some(existing) = self.resolved_notes.get(&pk) {
                return Ok(Some(existing.clone()));
            }
            let Some(row) = self.db.note_row(pk, ent)? else {
                return Ok(None);
            };
            let stored_title = row.title.clone();
            if row.password_protected.unwrap_or(0) != 0 {
                self.ctx
                    .report_skipped(&stored_title, Some(PROTECTED_REASON.to_string()));
                return Ok(None);
            }

            let document = decode_document(&row.data)
                .map_err(|e| ImportError::invalid_data(format!("note body: {e}")))?;
            let mut converter = NoteConverter::new(document);

            let source_title = text::note_title(converter.note_text(), &stored_title);
            let times = FileTimes::from_millis(
                Some(
                    self.db.decode_note_time(
                        row.creation_date3
                            .or(row.creation_date2)
                            .or(row.creation_date1),
                    ),
                ),
                Some(self.db.decode_note_time(row.modification_date1)),
            );
            let mut variables = serde_json::Map::new();
            variables.insert(
                "isPinned".to_string(),
                serde_json::Value::Bool(row.pinned.unwrap_or(0) == 1),
            );
            let title = self.base.render_title(&source_title, &variables);

            let note_folder = row
                .folder
                .and_then(|f| self.resolved_folders.get(&f).cloned())
                .unwrap_or_else(|| self.folder.clone());

            // Plan the destination path before converting: notes may
            // reference other notes, and references resolve to paths.
            let file_name = self.base.note_file_name(&title, &note_folder);
            // The first line is left out of the body because the note's name
            // carries it. A name that lost part of it (length limits, a title
            // template) would drop that text from the vault.
            if title != source_title
                || text::title_is_cut(converter.note_text())
                || util::file_name_is_cut(&title, &note_folder)
            {
                converter.keep_first_line();
            }
            let desired = if note_folder.is_empty() {
                file_name.clone()
            } else {
                format!("{note_folder}/{file_name}")
            };
            let claimed_in_run = self.planned_paths.contains(&desired.to_lowercase());
            // An earlier import of this note, by its Apple id and then by
            // path, is the one to update; anything else at the path is
            // another note and this one takes a free sibling.
            let earlier = match self.duplicates {
                DuplicateHandling::CreateCopy => None,
                _ if claimed_in_run => None,
                _ => self
                    .base
                    .previously_imported(self.vault, &desired, Some(&row.identifier))
                    .filter(|path| !self.planned_paths.contains(&path.to_lowercase())),
            };
            let on_disk = earlier.is_some();
            // An earlier import keeps its name when the note's first line has
            // changed since, so that name does not hold the new line.
            if earlier
                .as_deref()
                .is_some_and(|path| !is_name_of(note_name(path), note_name(&file_name)))
            {
                converter.keep_first_line();
            }
            let target_path = match earlier {
                Some(path) => path,
                None if claimed_in_run || self.vault.exists(&desired) => {
                    self.base.unique_path(self.vault, &note_folder, &file_name)
                }
                None => desired.clone(),
            };
            self.base.claim(&target_path);
            self.planned_paths.insert(target_path.to_lowercase());
            self.resolved_notes.insert(pk, target_path.clone());

            let deferred = DeferredNote {
                title,
                target_path: target_path.clone(),
                on_disk,
                times,
                variables,
                identifier: row.identifier,
                converter,
            };
            if self.note_depth >= MAX_INLINE_NOTE_DEPTH {
                // The linking note only needs the path, which is claimed.
                self.deferred_notes.push(deferred);
                return Ok(Some(target_path));
            }
            self.finish_note(deferred)?;
            Ok(Some(target_path))
        }

        /// Convert and write a note whose path is already planned.
        fn finish_note(&mut self, note: DeferredNote) -> Result<()> {
            let DeferredNote {
                title,
                target_path,
                on_disk,
                times,
                variables,
                identifier,
                mut converter,
            } = note;
            self.ctx.status(format!("Importing note {title}"));

            // The reference leaves a vault note alone when it is at least as
            // new as the Apple note: it was either written by that import
            // or edited by the user since, and overwriting loses the edit.
            // Checked before converting, so a kept note writes nothing.
            if on_disk && self.duplicates == DuplicateHandling::Update {
                if let (Some(on_disk_ms), Some(source_ms)) =
                    (self.vault.modified_ms(&target_path), times.modified_ms)
                {
                    if source_ms <= on_disk_ms {
                        self.ctx.report_skipped(
                            &title,
                            Some("it has not changed since the last import".to_string()),
                        );
                        return Ok(());
                    }
                }
            }

            self.note_depth += 1;
            let body = converter.format(self, false, &target_path);
            self.note_depth -= 1;
            let body = body?;
            let content =
                self.base
                    .apply_note_template(&title, &target_path, &body, Some(&variables), times);
            let content = if self.opts.save_source_id {
                apply_source_id(&content, &identifier)
            } else {
                content
            };

            if on_disk {
                match self.duplicates {
                    DuplicateHandling::Skip => {
                        self.ctx
                            .report_skipped(&title, Some("already in vault".to_string()));
                        return Ok(());
                    }
                    DuplicateHandling::Update => {
                        if self
                            .vault
                            .read_file(&target_path)
                            .map(|old| old == content.as_bytes())
                            .unwrap_or(false)
                        {
                            return Ok(());
                        }
                    }
                    // CreateCopy never reaches an on-disk path here.
                    DuplicateHandling::CreateCopy => {}
                }
            }

            self.vault
                .write_file(&target_path, content.as_bytes(), times)?;
            self.parsed_notes += 1;
            self.ctx.report_progress(self.parsed_notes, self.note_count);
            self.ctx.report_note_success(&title);
            Ok(())
        }

        /// Where an attachment's bytes live in the picked source tree,
        /// mirroring the reference's two candidates: under the owning
        /// account folder, or at the top level of the picked folder.
        fn read_attachment_source(&self, source_path: &str, account_uuid: &str) -> Result<Vec<u8>> {
            let account_candidate = format!("Accounts/{account_uuid}/{source_path}");
            let candidates = [account_candidate.as_str(), source_path];
            for candidate in &candidates {
                if let Some((_, file)) = self.find_source(candidate) {
                    return file.read_bytes();
                }
            }
            Err(ImportError::other(format!(
                "there is no file at {} or {}",
                candidates[0], candidates[1]
            )))
        }

        fn find_source(&self, rel: &str) -> Option<&(String, Arc<SourceFile>)> {
            self.sources
                .iter()
                .find(|(path, _)| path == rel)
                .or_else(|| {
                    self.sources
                        .iter()
                        .find(|(path, _)| path.ends_with(&format!("/{rel}")))
                })
                .or_else(|| {
                    // Only whole path components: a bare suffix match let
                    // `xMedia/<id>/a.png` stand in for `Media/<id>/a.png`
                    // and copied another folder's file into the note.
                    let lowered = rel.to_lowercase();
                    let nested = format!("/{lowered}");
                    self.sources.iter().find(|(path, _)| {
                        let path = path.to_lowercase();
                        path == lowered || path.ends_with(&nested)
                    })
                })
        }

        /// The account uuid an attachment belongs to (via its note's folder).
        fn account_uuid_for_note(&self, note_pk: Option<i64>) -> String {
            let Some(pk) = note_pk else {
                return String::new();
            };
            let Ok(folder_ent) = self.db.folder_ent() else {
                return String::new();
            };
            let Some(folder) = self.db.note_folder_of(pk, folder_ent).unwrap_or(None) else {
                return String::new();
            };
            let owner = self
                .owners
                .get(&folder)
                .copied()
                .or_else(|| {
                    self.db
                        .folder_row(folder, folder_ent)
                        .ok()
                        .flatten()
                        .map(|f| f.owner)
                })
                .unwrap_or(0);
            self.resolved_accounts
                .get(&owner)
                .map(|a| a.uuid.clone())
                .unwrap_or_default()
        }

        /// Build the copy plan for one attachment row by UTI.
        fn plan_attachment(&mut self, id: i64, uti_kind: &str) -> Result<Option<AttachmentPlan>> {
            let attachment_ent = self.db.attachment_ent()?;
            let media_ent = self.db.media_ent()?;

            let plan = if uti_kind == uti::MODIFIED_SCAN {
                // A PDF only seems to be generated when you modify the scan.
                let Some(row) = self.db.attachment_row(id, attachment_ent)? else {
                    return Ok(None);
                };
                let mut source_path = format!("FallbackPDFs/{}", row.identifier);
                if let Some(gen) = row
                    .fallback_pdf_generation
                    .as_ref()
                    .filter(|g| !g.is_empty())
                {
                    source_path.push_str(&format!("/{gen}"));
                }
                source_path.push_str("/FallbackPDF.pdf");
                AttachmentPlan {
                    source_path,
                    out_name: "Scan".to_string(),
                    out_ext: "pdf".to_string(),
                    creation: row.creation_date,
                    modification: row.modification_date,
                    note: row.note,
                    never_downloaded: false,
                }
            } else if uti_kind == uti::SCAN {
                let Some(row) = self.db.attachment_row(id, attachment_ent)? else {
                    return Ok(None);
                };
                AttachmentPlan {
                    source_path: format!(
                        "Previews/{}-1-{}x{}-0.jpeg",
                        row.identifier,
                        row.size_width.unwrap_or(0),
                        row.size_height.unwrap_or(0)
                    ),
                    out_name: "Scan Page".to_string(),
                    out_ext: "jpg".to_string(),
                    creation: row.creation_date,
                    modification: row.modification_date,
                    note: row.note,
                    never_downloaded: false,
                }
            } else if matches!(
                uti_kind,
                uti::DRAWING | uti::DRAWING_LEGACY | uti::DRAWING_LEGACY_2
            ) {
                let Some(row) = self.db.attachment_row(id, attachment_ent)? else {
                    return Ok(None);
                };
                // This combination means the drawing still exists only in the
                // cloud.
                let never_downloaded = row.fallback_generation.is_none()
                    && !row.has_drawing
                    && row.size_width.is_none_or(|w| w == 0);
                let source_path =
                    if let Some(gen) = row.fallback_generation.as_ref().filter(|g| !g.is_empty()) {
                        // macOS 14 / iOS 17 and above
                        format!("FallbackImages/{}/{gen}/FallbackImage.png", row.identifier)
                    } else {
                        format!("FallbackImages/{}.jpg", row.identifier)
                    };
                AttachmentPlan {
                    source_path,
                    out_name: "Drawing".to_string(),
                    out_ext: "png".to_string(),
                    creation: row.creation_date,
                    modification: row.modification_date,
                    note: row.note,
                    never_downloaded,
                }
            } else {
                let Some(row) = self.db.media_row(id, media_ent)? else {
                    return Ok(None);
                };
                let Some(filename) = row.filename.clone().filter(|f| !f.is_empty()) else {
                    return Ok(None);
                };
                let (out_name, out_ext) = match filename.rfind('.') {
                    Some(idx) if idx > 0 => {
                        (filename[..idx].to_string(), filename[idx + 1..].to_string())
                    }
                    _ => (filename, String::new()),
                };
                let mut source_path = format!("Media/{}", row.identifier);
                if let Some(gen) = row.generation.as_ref().filter(|g| !g.is_empty()) {
                    source_path.push_str(&format!("/{gen}"));
                }
                source_path.push_str(&format!("/{out_name}"));
                if !out_ext.is_empty() {
                    source_path.push_str(&format!(".{out_ext}"));
                }
                AttachmentPlan {
                    source_path,
                    out_name,
                    out_ext,
                    creation: row.creation_date,
                    modification: row.modification_date,
                    note: row.note,
                    never_downloaded: false,
                }
            };
            Ok(Some(plan))
        }

        /// Resolve an attachment row to a written vault file (its path).
        fn resolve_attachment_row(
            &mut self,
            id: i64,
            uti_kind: &str,
            has_fallback: bool,
        ) -> Option<String> {
            if let Some(existing) = self.resolved_attachments.get(&id) {
                return Some(existing.clone());
            }

            let plan = match self.plan_attachment(id, uti_kind) {
                Ok(Some(plan)) => plan,
                Ok(None) => {
                    // A missing row must not abort conversion once the note
                    // file exists.
                    if !has_fallback {
                        self.ctx.report_failed(
                            format!("Attachment {id}"),
                            Some(format!(
                                "no database row for an attachment of type {uti_kind}"
                            )),
                        );
                    }
                    return None;
                }
                Err(err) => {
                    if !has_fallback {
                        self.ctx.report_failed_err(format!("Attachment {id}"), err);
                    }
                    return None;
                }
            };

            let account_uuid = self.account_uuid_for_note(plan.note);
            let bytes = match self.read_attachment_source(&plan.source_path, &account_uuid) {
                Ok(bytes) => bytes,
                Err(err) => {
                    if has_fallback {
                        return None;
                    }
                    let label = self.describe_attachment(&plan.out_name, plan.note);
                    if plan.never_downloaded {
                        self.ctx
                            .report_skipped(&label, Some(NOT_DOWNLOADED_REASON.to_string()));
                        return None;
                    }
                    self.ctx.report_failed_err(&label, err);
                    return None;
                }
            };

            // Unknown extensions must be detected from the bytes themselves.
            let ext = if plan.out_ext.is_empty() {
                util::extension_from_bytes(&bytes)
                    .map(str::to_string)
                    .unwrap_or_default()
            } else {
                plan.out_ext.clone()
            };
            let attachment_name = if ext.is_empty() {
                plan.out_name.clone()
            } else {
                format!("{}.{}", plan.out_name, ext)
            };

            let times = FileTimes::from_millis(
                Some(self.db.decode_note_time(plan.creation)),
                Some(self.db.decode_note_time(plan.modification)),
            );
            match self.base.write_attachment(
                self.ctx,
                self.vault,
                &self.attachments_folder,
                &attachment_name,
                &bytes,
                times,
            ) {
                Ok(Some(path)) => {
                    self.resolved_attachments.insert(id, path.clone());
                    Some(path)
                }
                // Skipped as a duplicate: resolve to the existing name so
                // repeated links still point somewhere real.
                // write_attachment sanitizes the name, so the link must too.
                Ok(None) => Some(format!(
                    "{}/{}",
                    self.attachments_folder,
                    util::sanitize_attachment_name(&attachment_name, &self.attachments_folder)
                )),
                Err(err) => {
                    if has_fallback {
                        None
                    } else {
                        let label = self.describe_attachment(&plan.out_name, plan.note);
                        self.ctx.report_failed_err(&label, err);
                        None
                    }
                }
            }
        }

        /// A human label for an attachment failure: which note it hangs off.
        fn describe_attachment(&self, out_name: &str, note_pk: Option<i64>) -> String {
            if let Some(path) = note_pk.and_then(|pk| self.resolved_notes.get(&pk)) {
                return format!("{out_name} in {}", note_name(path));
            }
            if let Some(pk) = note_pk {
                if let Some(title) = self.db.title_by_pk(pk) {
                    if !title.is_empty() {
                        return format!("{out_name} in {title}");
                    }
                }
            }
            out_name.to_string()
        }
    }

    impl NoteContext for Run<'_> {
        fn omit_first_line(&self) -> bool {
            self.opts.omit_first_line
        }

        fn include_handwriting(&self) -> bool {
            self.opts.include_handwriting
        }

        fn strict_line_breaks(&self) -> bool {
            self.opts.strict_line_breaks
        }

        fn db(&self) -> &NotesDb {
            &self.db
        }

        fn resolve_attachment(
            &mut self,
            id: i64,
            uti_kind: &str,
            has_fallback: bool,
        ) -> Option<String> {
            Run::resolve_attachment_row(self, id, uti_kind, has_fallback)
        }

        fn report_undecodable(&mut self, kind: &str, note_path: &str, err: ImportError) {
            self.ctx
                .report_failed_err(format!("{kind} in {}", note_name(note_path)), err);
        }

        fn resolve_note(&mut self, pk: i64) -> Option<String> {
            let ent = match self.db.note_ent() {
                Ok(ent) => ent,
                Err(err) => {
                    self.ctx.report_failed_err(format!("Note {pk}"), err);
                    return None;
                }
            };
            match self.import_note(pk, ent) {
                Ok(path) => path,
                Err(err) => {
                    self.ctx.report_failed_err(format!("Note {pk}"), err);
                    None
                }
            }
        }
    }
}
