//! Vault-wide tag rename / move / nest command (Tags view context menu).

use crate::session::Session;
use std::sync::Arc;

use super::helpers::{clone_root, record_write, run_mutation};
use crate::metadata::{self, TagRenameOptions, TagRenameReport};
use crate::VaultError;

/// Rename tag `from` → `to` (nested `from/x` → `to/x`) in note bodies and
/// frontmatter `tags:`. `dry_run` returns the would-change file list without
/// writing (for the confirm dialog). `skip_paths` are left untouched and
/// reported in `skipped` (the frontend passes open tabs with unsaved edits so
/// a later save can't clobber the rewrite). Partial success is structured:
/// per-file write failures land in `errors`, not a bare `Err`.
#[tauri::command]
pub async fn rename_tag(
    from: String,
    to: String,
    dry_run: Option<bool>,
    skip_paths: Option<Vec<String>>,
    state: Session,
) -> Result<TagRenameReport, VaultError> {
    crate::commands::helpers::blocking(move || {
        let root = clone_root(&state)?;
        let mut opts = TagRenameOptions {
            dry_run: true,
            skip: skip_paths.unwrap_or_default(),
            ..TagRenameOptions::default()
        };
        // Read-only plan pass. Also gives the file list so echo suppression can be
        // recorded BEFORE the mutation (CLAUDE.md #38: a slow vault-wide pass
        // would otherwise let the debounced watcher fire first).
        let plan = metadata::rename_tag_in_vault(&root, &from, &to, &opts)?;
        if dry_run.unwrap_or(false) || plan.files.is_empty() {
            return Ok(plan);
        }
        for rel in &plan.files {
            record_write(&state, rel);
        }
        opts.dry_run = false;
        let worker_root = root.clone();
        let report = run_mutation(&state, move || {
            metadata::rename_tag_in_vault(&worker_root, &from, &to, &opts)
        })?;
        if state.vault_root().as_deref() == Some(root.as_path()) {
            let cache = Arc::clone(&state.cache);
            for rel in &report.files {
                // Refresh in case the apply pass touched a file the plan missed.
                record_write(&state, rel);
                let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
                let _ = c.index_path(&root, rel);
            }
        }
        Ok(report)
    })
    .await
}
