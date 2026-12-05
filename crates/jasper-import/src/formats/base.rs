//! Shared note-writing machinery used by every format importer.
//!
//! This is the port of the reference importer's abstract base class:
//! destination folder resolution, note-name sanitization, duplicate
//! handling (`create-copy` / `skip` / `update`), claimed-path tracking for
//! in-flight writes, attachment placement, and note-template application.
//! Formats compose the markdown body (frontmatter included) and delegate
//! the write through [`ImporterBase`].

use crate::context::ImportContext;
use crate::error::Result;
use crate::formats::FormatId;
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::util;
use crate::vault::{normalize_vault_path, parent_of, VaultWriter};
use std::collections::HashSet;
use std::sync::Mutex;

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
        }
    }

    /// The user's chosen output folder (vault-relative; `""` = root).
    pub fn output_folder(&self) -> &str {
        &self.output_folder
    }

    /// Resolve the destination folder for the importer's default
    /// subfolder: `<output_folder>/<default>` when an output folder was
    /// configured as empty, else `<output_folder>` itself. Creates it.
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
            .insert(path.to_string())
    }

    fn has_claimed(&self, path: &str) -> bool {
        self.claimed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(path)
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
        let at = |candidate: &str| -> String {
            if parent.is_empty() {
                candidate.to_string()
            } else {
                format!("{parent}/{candidate}")
            }
        };

        let candidate = at(name);
        if !self.is_taken(vault, &candidate) {
            return candidate;
        }

        let (stem, ext) = match name.rfind('.') {
            Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
            _ => (name, ""),
        };
        for n in 1..100u32 {
            let candidate = at(&format!("{stem} {n}{ext}"));
            if !self.is_taken(vault, &candidate) {
                return candidate;
            }
        }
        // Deterministic fallback: never fail an import over naming.
        for n in 100..100_000u32 {
            let candidate = at(&format!("{stem} {n}{ext}"));
            if !self.is_taken(vault, &candidate) {
                return candidate;
            }
        }
        at(name)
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
        let Some(template) = self.note_template.as_ref().filter(|t| !t.trim().is_empty()) else {
            return content.to_string();
        };
        let mut namespace =
            crate::template::base_variables(title, target_path, content, times, self.format.id());
        if let Some(vars) = vars {
            crate::template::merge_variables(&mut namespace, vars);
        }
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

        let exists = vault.exists(&desired_path);
        let target_path = if exists && self.duplicates == DuplicateHandling::CreateCopy {
            self.unique_path(vault, parent, &file_name)
        } else {
            desired_path.clone()
        };

        if exists {
            match self.duplicates {
                DuplicateHandling::Skip => {
                    let reason = "already in vault".to_string();
                    ctx.report_skipped(title, Some(reason.clone()));
                    return Ok(NoteOutcome::Skipped {
                        path: target_path,
                        reason,
                    });
                }
                DuplicateHandling::Update => {
                    let new_content = self.apply_note_template(
                        title,
                        &target_path,
                        content,
                        extra.template_variables.as_ref(),
                        extra.times,
                    );
                    if vault
                        .read_file(&target_path)
                        .map(|old| old == new_content.as_bytes())
                        .unwrap_or(false)
                    {
                        return Ok(NoteOutcome::Unchanged { path: target_path });
                    }
                    vault.write_file(&target_path, new_content.as_bytes(), extra.times)?;
                    self.claim(&target_path);
                    return Ok(NoteOutcome::Updated { path: target_path });
                }
                DuplicateHandling::CreateCopy => {
                    // Fall through to create at target_path (already unique).
                }
            }
        }

        let new_content = self.apply_note_template(
            title,
            &target_path,
            content,
            extra.template_variables.as_ref(),
            extra.times,
        );
        if !self.claim(&target_path) {
            // Claimed earlier in this run (same name written twice in one
            // batch): find a free sibling.
            let free = self.unique_path(vault, parent, &file_name);
            vault.write_file(&free, new_content.as_bytes(), extra.times)?;
            self.claim(&free);
            return Ok(NoteOutcome::Created { path: free });
        }
        vault.write_file(&target_path, new_content.as_bytes(), extra.times)?;
        Ok(NoteOutcome::Created { path: target_path })
    }

    /// Write one binary attachment, honoring duplicate handling. Returns
    /// the path it landed at (or `None` when skipped). Existing same-name
    /// bytes are reused instead of duplicated.
    pub fn write_attachment(
        &self,
        ctx: &ImportContext,
        vault: &dyn VaultWriter,
        folder: &str,
        name: &str,
        bytes: &[u8],
        times: FileTimes,
    ) -> Result<Option<String>> {
        let clean = util::sanitize_file_name(name, folder);
        let desired = if folder.is_empty() {
            clean.clone()
        } else {
            format!("{folder}/{clean}")
        };

        if vault.exists(&desired) {
            match self.duplicates {
                DuplicateHandling::Skip => {
                    ctx.report_skipped(&clean, Some("already in vault".into()));
                    return Ok(None);
                }
                DuplicateHandling::CreateCopy => {
                    if vault
                        .read_file(&desired)
                        .map(|old| old == bytes)
                        .unwrap_or(false)
                    {
                        // Identical attachment; keep the existing file.
                        return Ok(Some(desired));
                    }
                    let free = self.unique_path(vault, folder, &clean);
                    vault.write_file(&free, bytes, times)?;
                    self.claim(&free);
                    ctx.report_attachment_success(&free);
                    return Ok(Some(free));
                }
                DuplicateHandling::Update => {
                    vault.write_file(&desired, bytes, times)?;
                    self.claim(&desired);
                    ctx.report_attachment_success(&desired);
                    return Ok(Some(desired));
                }
            }
        }

        vault.write_file(&desired, bytes, times)?;
        self.claim(&desired);
        ctx.report_attachment_success(&desired);
        Ok(Some(desired))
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

        // Update with identical content -> unchanged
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
