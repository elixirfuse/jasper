//! Shared note-writing machinery used by every format importer.
//!
//! This is the port of the reference importer's abstract base class:
//! destination folder resolution, note-name sanitization, duplicate
//! handling (`create-copy` / `skip` / `update`), claimed-path tracking for
//! in-flight writes, attachment placement, and note-template application.
//! Formats compose the markdown body (frontmatter included) and delegate
//! the write through [`ImporterBase`].

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::formats::FormatId;
use crate::options::{DuplicateHandling, ImportOptions};
use crate::source_ids::{self, SourceIdIndex};
use crate::time::FileTimes;
use crate::util;
use crate::vault::{normalize_vault_path, parent_of, VaultWriter};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};

/// What happened to one note the importer planned to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteOutcome {
    /// Written as a new file at `path`.
    Created { path: String },
    /// Existing file updated at `path`.
    Updated { path: String },
    /// Left untouched because the content matched what exists.
    Unchanged { path: String },
    /// Skipped per duplicate handling; `reason` was reported to the log.
    Skipped { path: String, reason: String },
}

impl NoteOutcome {
    /// Whether this outcome actually wrote bytes.
    pub fn written(&self) -> bool {
        matches!(
            self,
            NoteOutcome::Created { .. } | NoteOutcome::Updated { .. }
        )
    }

    /// Destination path of the planned note.
    pub fn path(&self) -> &str {
        match self {
            NoteOutcome::Created { path } => path,
            NoteOutcome::Updated { path } => path,
            NoteOutcome::Unchanged { path } => path,
            NoteOutcome::Skipped { path, .. } => path,
        }
    }
}

/// Extra inputs for one note write.
#[derive(Debug, Clone, Default)]
pub struct NoteWrite {
    /// Birth/modification times to restore on the written file.
    pub times: FileTimes,
    /// Template variables from the source row/note, exposed as
    /// `{{source.key}}` and merged into the variable namespace.
    pub template_variables: Option<serde_json::Map<String, serde_json::Value>>,
    /// Stable id of the note in its source (see [`crate::source_ids`]).
    /// Used only when the importer called `with_source_ids`; an invalid id
    /// (empty, oversized, control characters) is ignored.
    pub source_id: Option<String>,
}

/// How an importer records and matches source ids.
#[derive(Debug, Clone, Copy)]
struct SourceIds {
    property: &'static str,
    /// Stamp the id into written notes (the reference's `saveSourceId`).
    save: bool,
}

/// Per-run state shared by all writes of one importer run.
pub struct ImporterBase {
    format: FormatId,
    duplicates: DuplicateHandling,
    note_template: Option<String>,
    title_template: Option<String>,
    output_folder: String,
    /// Vault-relative paths claimed during this run, so concurrent-planned
    /// writes (same title in one batch) do not collide before the vault
    /// sees them.
    claimed: Mutex<HashSet<String>>,
    /// `unique_path` resume points: first-choice path -> the suffix to
    /// try first. Taken paths only accumulate during a run, so lower
    /// suffixes stay taken; probing ` 1`, ` 2`... from the start on every
    /// call made N same-named notes cost O(N^2) existence checks.
    next_suffix: Mutex<HashMap<String, u32>>,
    /// Attachments placed this run: (claim key of the first-choice path,
    /// content hash) -> where they landed, so one attachment referenced
    /// twice is shared wherever it landed.
    placed: Mutex<HashMap<(String, u64), String>>,
    /// Per first-choice attachment path: how many leading candidates
    /// (`img.png`, `img 1.png`, ...) this run has claimed. Claims only
    /// accumulate, so they are skipped without probing again; N same-named
    /// attachments otherwise cost O(N^2) checks.
    attachment_skip: Mutex<HashMap<String, u32>>,
    source_ids: Option<SourceIds>,
    /// Vault notes by recorded source id, scanned on first use.
    id_index: OnceLock<SourceIdIndex>,
}

/// What an occupied attachment path holds, compared with the attachment
/// about to be written (the reference's `AttachmentVerdict`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AttachmentVerdict {
    /// These exact bytes: share the file.
    Same,
    /// This attachment as an earlier import wrote it, older than the source.
    Stale,
    /// Some other file that happens to have the name.
    Another,
}

impl ImporterBase {
    /// Build run state from options and the importer identity.
    pub fn new(format: FormatId, opts: &ImportOptions) -> Self {
        Self {
            format,
            duplicates: opts.duplicates,
            note_template: opts.note_template.clone(),
            title_template: opts.title_template.clone(),
            output_folder: opts.output_folder.clone(),
            claimed: Mutex::new(HashSet::new()),
            next_suffix: Mutex::new(HashMap::new()),
            placed: Mutex::new(HashMap::new()),
            attachment_skip: Mutex::new(HashMap::new()),
            source_ids: None,
            id_index: OnceLock::new(),
        }
    }

    /// Record each note's source id under the frontmatter key `property`
    /// (when `save`) and match earlier imports by it before their path, so
    /// a note renamed in the source updates its earlier import in place.
    pub fn with_source_ids(mut self, property: &'static str, save: bool) -> Self {
        self.source_ids = Some(SourceIds { property, save });
        self
    }

    /// The validated source id of a write, when this importer tracks ids.
    fn source_id_of<'a>(&self, extra: &'a NoteWrite) -> Option<&'a str> {
        self.source_ids?;
        source_ids::valid_source_id(extra.source_id.as_deref()?)
    }

    /// The vault note an earlier import of this source note wrote, if any
    /// (the reference's `previouslyImported`): first the one note recording
    /// this source id, unless this run already took it; else the note at
    /// the expected path, unless it records a different id. Notes imported
    /// before ids were recorded still match by path.
    pub fn previously_imported(
        &self,
        vault: &dyn VaultWriter,
        desired_path: &str,
        source_id: Option<&str>,
    ) -> Option<String> {
        let tracked = self
            .source_ids
            .zip(source_id.and_then(source_ids::valid_source_id));
        if let Some((ids, id)) = tracked {
            let index = self
                .id_index
                .get_or_init(|| SourceIdIndex::scan(vault, ids.property));
            if let Some(path) = index.get(id) {
                if !self.has_claimed(path) && vault.exists(path) && !vault.is_folder(path) {
                    return Some(path.to_string());
                }
            }
        }
        // A second source note with this path needs its own file.
        if self.has_claimed(desired_path)
            || !vault.exists(desired_path)
            || vault.is_folder(desired_path)
        {
            return None;
        }
        if let Some((ids, id)) = tracked {
            let small = vault
                .file_size(desired_path)
                .is_some_and(|len| len <= source_ids::MAX_TEXT_FILE_SIZE);
            if small {
                if let Ok(bytes) = vault.read_file(desired_path) {
                    let recorded =
                        source_ids::recorded_id(&String::from_utf8_lossy(&bytes), ids.property);
                    if recorded.is_some_and(|recorded| recorded != id) {
                        return None;
                    }
                }
            }
        }
        Some(desired_path.to_string())
    }

    /// Template the note, then stamp its source id when configured.
    fn final_content(
        &self,
        title: &str,
        path: &str,
        content: &str,
        extra: &NoteWrite,
        source_id: Option<&str>,
    ) -> String {
        let rendered = self.render_with_source_id(
            title,
            path,
            content,
            extra.template_variables.as_ref(),
            extra.times,
            source_id,
        );
        match (self.source_ids, source_id) {
            (Some(ids), Some(id)) if ids.save => source_ids::stamp(&rendered, ids.property, id),
            _ => rendered,
        }
    }

    /// How this run treats notes already in the vault.
    pub fn duplicates(&self) -> DuplicateHandling {
        self.duplicates
    }

    /// The user's chosen output folder (vault-relative; `""` = root).
    pub fn output_folder(&self) -> &str {
        &self.output_folder
    }

    /// Resolve the destination folder: `default_subfolder` when no output
    /// folder was configured, else the output folder itself. Creates it.
    pub fn resolve_output_folder(
        &self,
        vault: &dyn VaultWriter,
        default_subfolder: &str,
    ) -> Result<String> {
        let path = if self.output_folder.trim().is_empty() {
            default_subfolder.to_string()
        } else {
            self.output_folder.clone()
        };
        let path = normalize_vault_path(&path)?;
        if !path.is_empty() {
            vault.create_folder(&path)?;
        }
        Ok(path)
    }

    /// Claim a vault-relative path for this run; returns false when it was
    /// already claimed.
    pub fn claim(&self, path: &str) -> bool {
        self.claimed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(claim_key(path))
    }

    pub(crate) fn has_claimed(&self, path: &str) -> bool {
        self.claimed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(&claim_key(path))
    }

    /// Whether a path is taken either on disk or by an in-flight write.
    pub fn is_taken(&self, vault: &dyn VaultWriter, path: &str) -> bool {
        self.has_claimed(path) || vault.exists(path)
    }

    /// Sanitize a note title into a `.md` file name (strips a trailing
    /// `.md` before re-adding it).
    pub fn note_file_name(&self, title: &str, parent: &str) -> String {
        let stripped = util::sanitize_file_name(title, parent);
        let stripped = stripped.strip_suffix(".md").unwrap_or(&stripped);
        format!("{stripped}.md")
    }

    /// A free path for `name` under `parent`, appending ` 2`, ` 3`...
    /// style suffixes (before the extension) until untaken.
    pub fn unique_path(&self, vault: &dyn VaultWriter, parent: &str, name: &str) -> String {
        let (stem, ext) = match name.rfind('.') {
            Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
            _ => (name, ""),
        };
        self.unique_path_for(vault, parent, stem, ext)
    }

    /// [`unique_path`](Self::unique_path) for a folder: what follows a dot
    /// in its name is no extension, so the suffix goes last.
    pub fn unique_folder_path(&self, vault: &dyn VaultWriter, parent: &str, name: &str) -> String {
        self.unique_path_for(vault, parent, name, "")
    }

    fn unique_path_for(
        &self,
        vault: &dyn VaultWriter,
        parent: &str,
        stem: &str,
        ext: &str,
    ) -> String {
        let at = |candidate: &str| -> String {
            if parent.is_empty() {
                candidate.to_string()
            } else {
                format!("{parent}/{candidate}")
            }
        };

        let candidate = at(&format!("{stem}{ext}"));
        if !self.is_taken(vault, &candidate) {
            return candidate;
        }

        let start = self
            .next_suffix
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&candidate)
            .copied()
            .unwrap_or(1);
        // No fixed ceiling: falling back to `name` once a ceiling was hit
        // handed back a taken path and the write overwrote that note. The
        // remembered resume point keeps the total search linear.
        for n in start..u32::MAX {
            let suffixed = at(&format!("{stem} {n}{ext}"));
            if !self.is_taken(vault, &suffixed) {
                // Resume at `n` itself: the caller may not use it.
                self.next_suffix
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .insert(candidate, n);
                return suffixed;
            }
        }
        // Unreachable in practice (4 billion siblings).
        at(&format!("{stem} {}{ext}", u32::MAX))
    }

    /// Create nested folders for a sanitized relative path; returns the
    /// normalized path.
    pub fn ensure_folder(&self, vault: &dyn VaultWriter, path: &str) -> Result<String> {
        let path = normalize_vault_path(path)?;
        if !path.is_empty() {
            vault.create_folder(&path)?;
        }
        Ok(path)
    }

    /// Create the destination folder for a note's `location` segment
    /// (e.g. a CSV row's `{{location}}`), under `parent`.
    pub fn ensure_subfolder(
        &self,
        vault: &dyn VaultWriter,
        parent: &str,
        location: &str,
    ) -> Result<String> {
        let sanitized = util::sanitize_file_path(location, parent);
        let full = if parent.is_empty() {
            sanitized
        } else {
            format!("{parent}/{sanitized}")
        };
        self.ensure_folder(vault, &full)
    }

    /// Render the title template (when configured) against variables.
    pub fn render_title(
        &self,
        fallback_title: &str,
        vars: &serde_json::Map<String, serde_json::Value>,
    ) -> String {
        match &self.title_template {
            Some(t) if !t.trim().is_empty() => {
                let rendered = crate::template::render_template(t, vars);
                let trimmed = rendered.trim().to_string();
                if trimmed.is_empty() {
                    fallback_title.to_string()
                } else {
                    trimmed
                }
            }
            _ => fallback_title.to_string(),
        }
    }

    /// Apply the note template (when configured) around a note body.
    pub fn apply_note_template(
        &self,
        title: &str,
        target_path: &str,
        content: &str,
        vars: Option<&serde_json::Map<String, serde_json::Value>>,
        times: FileTimes,
    ) -> String {
        self.render_with_source_id(title, target_path, content, vars, times, None)
    }

    /// [`Self::apply_note_template`] with the note's tracked source id, so
    /// `{{sourceId}}` is filled for every format that records one.
    fn render_with_source_id(
        &self,
        title: &str,
        target_path: &str,
        content: &str,
        vars: Option<&serde_json::Map<String, serde_json::Value>>,
        times: FileTimes,
        source_id: Option<&str>,
    ) -> String {
        let Some(template) = self.note_template.as_ref().filter(|t| !t.trim().is_empty()) else {
            return content.to_string();
        };
        // Format variables first, common ones last: per the template.rs
        // contract the common names (`title`, `path`, ...) win collisions,
        // and the format's own value stays reachable as `{{source.*}}`.
        let mut namespace = serde_json::Map::new();
        if let Some(vars) = vars {
            crate::template::merge_variables(&mut namespace, vars);
        }
        namespace.extend(crate::template::base_variables(
            title,
            target_path,
            content,
            times,
            self.format.id(),
        ));
        let format_id = vars
            .and_then(|v| v.get("sourceId"))
            .and_then(|v| v.as_str())
            .filter(|id| !id.is_empty());
        let id = source_id
            .filter(|id| !id.is_empty())
            .or(format_id)
            .unwrap_or("");
        namespace.insert("sourceId".into(), serde_json::Value::String(id.to_string()));
        crate::template::render_template(template, &namespace)
    }

    /// Write (create/copy/update/skip) one note. Reports the outcome and
    /// restores times. The `content` argument is the full markdown
    /// (frontmatter included); the note template wraps the body when set.
    pub fn write_note(
        &self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        parent: &str,
        title: &str,
        content: &str,
        extra: NoteWrite,
    ) -> Result<NoteOutcome> {
        let file_name = self.note_file_name(title, parent);
        let desired_path = if parent.is_empty() {
            file_name.clone()
        } else {
            format!("{parent}/{file_name}")
        };
        let source_id = self.source_id_of(&extra);
        let previous = match self.duplicates {
            DuplicateHandling::CreateCopy => None,
            _ => self.previously_imported(vault, &desired_path, source_id),
        };
        match previous {
            Some(target_path) => {
                self.write_planned_note(ctx, vault, title, &target_path, true, content, extra)
            }
            None => {
                // A new note: the expected path when free, else a free
                // sibling (a copy, another source note's file, or this
                // run's own output).
                let target_path = if self.is_taken(vault, &desired_path) {
                    self.unique_path(vault, parent, &file_name)
                } else {
                    desired_path
                };
                self.write_planned_note(ctx, vault, title, &target_path, false, content, extra)
            }
        }
    }

    /// Write a note whose path the importer already planned (the
    /// reference's `writePlannedNote`). `earlier` says the path holds this
    /// note's earlier import (from [`Self::previously_imported`]): `Skip`
    /// leaves it, `Update` rewrites it unless unchanged or edited in the
    /// vault since. Otherwise the path is new and the note is created.
    #[allow(clippy::too_many_arguments)]
    pub fn write_planned_note(
        &self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        title: &str,
        target_path: &str,
        earlier: bool,
        content: &str,
        extra: NoteWrite,
    ) -> Result<NoteOutcome> {
        let source_id = self.source_id_of(&extra);
        let target_path = target_path.to_string();
        // Taken for this run whatever happens next, so a second source note
        // with the same name gets its own file.
        self.claim(&target_path);
        if !earlier {
            let new_content = self.final_content(title, &target_path, content, &extra, source_id);
            vault.write_file(&target_path, new_content.as_bytes(), extra.times)?;
            return Ok(NoteOutcome::Created { path: target_path });
        }
        if self.duplicates == DuplicateHandling::Skip {
            let reason = "already in vault".to_string();
            ctx.report_skipped(title, Some(reason.clone()));
            return Ok(NoteOutcome::Skipped {
                path: target_path,
                reason,
            });
        }
        let new_content = self.final_content(title, &target_path, content, &extra, source_id);
        if vault
            .read_file(&target_path)
            .map(|old| old == new_content.as_bytes())
            .unwrap_or(false)
        {
            return Ok(NoteOutcome::Unchanged { path: target_path });
        }
        // An import writes the source's time onto the note, so a vault note
        // at least as new as its source is either untouched since that
        // import or edited by the user since; overwriting would lose the
        // edit. Unknown times fall back to the content comparison above.
        if let (Some(on_disk), Some(source)) =
            (vault.modified_ms(&target_path), extra.times.modified_ms)
        {
            if on_disk >= source {
                let reason = if on_disk == source {
                    "unchanged since the last import"
                } else {
                    "edited in the vault since the last import"
                };
                ctx.report_skipped(title, Some(reason.to_string()));
                return Ok(NoteOutcome::Skipped {
                    path: target_path,
                    reason: reason.to_string(),
                });
            }
        }
        vault.write_file(&target_path, new_content.as_bytes(), extra.times)?;
        Ok(NoteOutcome::Updated { path: target_path })
    }

    /// Write one binary attachment. Returns the path it landed at.
    ///
    /// A name is not an identity, so each candidate (`img.png`, `img 1.png`,
    /// ...) that is occupied is judged first, as the reference does:
    /// identical bytes are shared; this attachment from an earlier import
    /// (same creation time) is reused, or rewritten in place under `Update`
    /// when the source is newer; anything else is passed over, never
    /// touched. Passing over a stale copy instead left one more sibling per
    /// re-import. The `Option` is kept for callers; this always returns
    /// `Some` on success.
    pub fn write_attachment(
        &self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        folder: &str,
        name: &str,
        bytes: &[u8],
        times: FileTimes,
    ) -> Result<Option<String>> {
        let clean = util::sanitize_attachment_name(name, folder);
        let at = |candidate: &str| -> String {
            if folder.is_empty() {
                candidate.to_string()
            } else {
                format!("{folder}/{candidate}")
            }
        };
        let desired = at(&clean);
        let first_key = claim_key(&desired);
        let placed_key = (first_key.clone(), content_hash(bytes));

        // Already placed this run (one attachment, several references).
        let known = lock(&self.placed).get(&placed_key).cloned();
        if let Some(path) = known {
            if vault.read_file(&path).is_ok_and(|old| old == bytes) {
                return Ok(Some(path));
            }
        }

        let (stem, ext) = match clean.rfind('.') {
            Some(idx) if idx > 0 => (&clean[..idx], &clean[idx..]),
            _ => (clean.as_str(), ""),
        };
        let start = lock(&self.attachment_skip)
            .get(&first_key)
            .copied()
            .unwrap_or(0);
        let mut leading_claims = true;
        for n in start..u32::MAX {
            let candidate = if n == 0 {
                desired.clone()
            } else {
                at(&format!("{stem} {n}{ext}"))
            };
            // This run's own output (or a planned note): never another
            // attachment's file. Identical bytes were shared above.
            if self.has_claimed(&candidate) {
                if leading_claims {
                    lock(&self.attachment_skip).insert(first_key.clone(), n + 1);
                }
                continue;
            }
            leading_claims = false;

            if vault.exists(&candidate) {
                match self.attachment_verdict(vault, &candidate, bytes, times) {
                    AttachmentVerdict::Another => continue,
                    AttachmentVerdict::Same => {}
                    AttachmentVerdict::Stale => {
                        // Skip leaves what is there even when the source
                        // has moved on; Update brings it up to date.
                        if self.duplicates == DuplicateHandling::Update {
                            vault.write_file(&candidate, bytes, times)?;
                            ctx.report_attachment_success(&candidate);
                        }
                    }
                }
            } else {
                vault.write_file(&candidate, bytes, times)?;
                ctx.report_attachment_success(&candidate);
            }
            self.claim(&candidate);
            lock(&self.placed).insert(placed_key, candidate.clone());
            return Ok(Some(candidate));
        }
        // Unreachable in practice (4 billion siblings).
        Err(ImportError::other(format!(
            "no free name for attachment {desired}"
        )))
    }

    /// Judge a file already at an attachment's path.
    pub(crate) fn attachment_verdict(
        &self,
        vault: &dyn VaultWriter,
        path: &str,
        bytes: &[u8],
        times: FileTimes,
    ) -> AttachmentVerdict {
        let size_fits = vault
            .file_size(path)
            .is_none_or(|len| len == bytes.len() as u64);
        if size_fits && vault.read_file(path).is_ok_and(|old| old == bytes) {
            return AttachmentVerdict::Same;
        }
        // Create-copy never reuses a file whose bytes differ.
        if self.duplicates == DuplicateHandling::CreateCopy {
            return AttachmentVerdict::Another;
        }
        // An import stamps the source's creation time on the file and an
        // edit does not change it, so a match is this attachment as an
        // earlier import wrote it. Unknown times prove nothing.
        match (times.created_ms, vault.created_ms(path)) {
            (Some(source), Some(on_disk)) if source == on_disk => {}
            _ => return AttachmentVerdict::Another,
        }
        match (times.modified_ms, vault.modified_ms(path)) {
            (Some(source), Some(on_disk)) if source > on_disk => AttachmentVerdict::Stale,
            // Not older than the source (or unknown): keep the vault's copy,
            // which may carry the user's own edit.
            _ => AttachmentVerdict::Same,
        }
    }

    /// Ensure the parent folder of a note path exists, returning the
    /// normalized parent (helper for formats that build deep trees).
    pub fn ensure_parent_of(&self, vault: &dyn VaultWriter, path: &str) -> Result<String> {
        let normalized = normalize_vault_path(path)?;
        match parent_of(&normalized) {
            Some(parent) => self.ensure_folder(vault, &parent),
            None => Ok(String::new()),
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Run-local content fingerprint; a hit is confirmed by comparing bytes.
fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Claim-set key: macOS and Windows vaults are case-insensitive, so
/// `Image.png` and `image.png` are one file there and must not both be
/// handed out in one run (the reference lowercases its claims too).
fn claim_key(path: &str) -> String {
    normalize_vault_path(path)
        .unwrap_or_else(|_| path.to_string())
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::MemoryVaultWriter;

    fn make_base(duplicates: DuplicateHandling) -> ImporterBase {
        let opts = ImportOptions {
            duplicates,
            ..Default::default()
        };
        ImporterBase::new(FormatId::Csv, &opts)
    }

    #[test]
    fn creates_notes_and_reports() {
        let base = make_base(DuplicateHandling::CreateCopy);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let out = base
            .write_note(
                &ctx,
                &vault,
                "CSV import",
                "My Note",
                "body",
                NoteWrite::default(),
            )
            .unwrap();
        assert_eq!(out.path(), "CSV import/My Note.md");
        assert!(out.written());
        assert!(vault.exists("CSV import/My Note.md"));
        assert_eq!(ctx.stats().notes, 0); // caller reports note success
    }

    #[test]
    fn duplicate_modes_behave() {
        let vault = MemoryVaultWriter::new();
        vault
            .write_file("N.md", b"old", FileTimes::default())
            .unwrap();

        // Skip
        let base = make_base(DuplicateHandling::Skip);
        let ctx = ImportContext::new();
        let out = base
            .write_note(&ctx, &vault, "", "N", "new", NoteWrite::default())
            .unwrap();
        assert!(matches!(out, NoteOutcome::Skipped { .. }));
        assert_eq!(vault.read_file("N.md").unwrap(), b"old");

        // Update
        let base = make_base(DuplicateHandling::Update);
        let out = base
            .write_note(&ctx, &vault, "", "N", "new", NoteWrite::default())
            .unwrap();
        assert!(matches!(out, NoteOutcome::Updated { .. }));
        assert_eq!(vault.read_file("N.md").unwrap(), b"new");

        // Re-import (a new run) with identical content -> unchanged
        let base = make_base(DuplicateHandling::Update);
        let out = base
            .write_note(&ctx, &vault, "", "N", "new", NoteWrite::default())
            .unwrap();
        assert!(matches!(out, NoteOutcome::Unchanged { .. }));

        // CreateCopy
        let base = make_base(DuplicateHandling::CreateCopy);
        let out = base
            .write_note(&ctx, &vault, "", "N", "other", NoteWrite::default())
            .unwrap();
        assert_eq!(out.path(), "N 1.md");
    }

    #[test]
    fn unique_paths_never_collide_in_batch() {
        let base = make_base(DuplicateHandling::CreateCopy);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        for i in 0..5 {
            let out = base
                .write_note(
                    &ctx,
                    &vault,
                    "",
                    "Same",
                    &format!("v{i}"),
                    NoteWrite::default(),
                )
                .unwrap();
            assert!(matches!(out, NoteOutcome::Created { .. }));
        }
        assert!(vault.exists("Same.md"));
        assert!(vault.exists("Same 1.md"));
        assert!(vault.exists("Same 4.md"));
    }

    #[test]
    fn attachments_dedupe_identical_bytes() {
        let base = make_base(DuplicateHandling::CreateCopy);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let first = base
            .write_attachment(
                &ctx,
                &vault,
                "Media",
                "img.png",
                &[1, 2, 3],
                FileTimes::default(),
            )
            .unwrap();
        let second = base
            .write_attachment(
                &ctx,
                &vault,
                "Media",
                "img.png",
                &[1, 2, 3],
                FileTimes::default(),
            )
            .unwrap();
        assert_eq!(first, second);
        let files = vault.file_count();
        let different = base
            .write_attachment(&ctx, &vault, "Media", "img.png", &[9], FileTimes::default())
            .unwrap();
        assert_ne!(first, different);
        assert_eq!(vault.file_count(), files + 1);
    }

    #[test]
    fn long_attachment_names_keep_their_extension() {
        // 81 CJK characters plus `.pdf` is 247 bytes: legal on disk, over
        // the vault's name budget.
        let base = make_base(DuplicateHandling::CreateCopy);
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let name = format!("{}.pdf", "\u{6587}".repeat(81));
        let write = |bytes: &[u8]| {
            base.write_attachment(&ctx, &vault, "Media", &name, bytes, FileTimes::default())
                .unwrap()
                .unwrap()
        };
        let first = write(b"one");
        assert_eq!(first, format!("Media/{}.pdf", "\u{6587}".repeat(78)));
        // A different file of that name gets a sibling, not a cut name.
        let second = write(b"two");
        assert_eq!(second, format!("Media/{} 1.pdf", "\u{6587}".repeat(78)));

        // What follows a dot is not always an extension.
        let sentence = format!("One. {}", "word ".repeat(60));
        let path = base
            .write_attachment(&ctx, &vault, "", &sentence, b"x", FileTimes::default())
            .unwrap()
            .unwrap();
        assert!(path.starts_with("One. word") && path.len() <= 240, "{path}");
    }

    #[test]
    fn title_template_renames() {
        let opts = ImportOptions {
            title_template: Some("{{source.name}}".into()),
            ..Default::default()
        };
        let base = ImporterBase::new(FormatId::Csv, &opts);
        let mut source = serde_json::Map::new();
        source.insert("name".into(), serde_json::Value::String("From Row".into()));
        let mut vars = serde_json::Map::new();
        crate::template::merge_variables(&mut vars, &source);
        assert_eq!(base.render_title("fallback", &vars), "From Row");

        let mut empty_source = serde_json::Map::new();
        empty_source.insert("name".into(), serde_json::Value::String("".into()));
        let mut empty_vars = serde_json::Map::new();
        crate::template::merge_variables(&mut empty_vars, &empty_source);
        assert_eq!(base.render_title("fallback", &empty_vars), "fallback");
    }
}

#[cfg(test)]
#[path = "base_tests.rs"]
mod extra_tests;

#[cfg(test)]
#[path = "base_attachment_tests.rs"]
mod attachment_tests;

#[cfg(test)]
#[path = "base_source_id_tests.rs"]
mod source_id_tests;
