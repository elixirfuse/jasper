//! `merge_notes`: Note Composer merge. Core in [`crate::note_merge`].

use crate::session::Session;
use std::sync::Arc;

use tauri::AppHandle;

use super::helpers::{clone_root, record_write, run_mutation, with_root};
use crate::note_merge::{merge_notes_at, MergeReport};
use crate::{fsio, VaultError};

/// Merge `sources` into `target` (`create_target` = "Into new note"), then
/// delete each source via `delete_mode` and retarget links to it.
///
/// Ordering per CLAUDE.md: every path we know we will touch (target + each
/// source) is echo-recorded BEFORE the mutation; files touched by the link
/// rewrite are recorded after (same as `rename_entry`) and reindexed.
#[tauri::command]
pub fn merge_notes(
    sources: Vec<String>,
    target: String,
    create_target: bool,
    delete_mode: String,
    app: AppHandle,
    state: Session,
) -> Result<MergeReport, VaultError> {
    if sources.len() > 500 {
        return Err(VaultError::InvalidPath(
            "too many notes to merge at once".into(),
        ));
    }
    // File Recovery: pre-image of every source before it is deleted.
    for s in &sources {
        if s.ends_with(".md") {
            if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, s)) {
                super::recovery::snapshot_hook(&app, &state, s, &current, true);
            }
        }
    }
    let root = clone_root(&state)?;
    record_write(&state, &target);
    for s in &sources {
        record_write(&state, s);
    }
    let (r, srcs, tgt, mode) = (root.clone(), sources.clone(), target.clone(), delete_mode);
    let report = run_mutation(&state, move || {
        merge_notes_at(&r, &srcs, &tgt, create_target, &mode)
    })?;

    if state.vault_root().as_deref() == Some(root.as_path()) {
        for rel in &report.touched {
            record_write(&state, rel);
        }
        let cache = Arc::clone(&state.cache);
        let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
        for s in report.sources.iter().filter(|s| s.deleted) {
            c.remove_path_no_recompute(&s.source);
        }
        let _ = c.index_path_no_recompute(&root, &target);
        for rel in &report.touched {
            let _ = c.index_path_no_recompute(&root, rel);
        }
        c.recompute_links();
    }
    Ok(report)
}
