use serde::Serialize;
use std::sync::Arc;
use tauri::State;

use super::helpers::{clone_root, mutate_and_record, record_write, run_mutation, with_root};
use crate::{fsio, metadata, AppState, FileNode, FileStat, VaultError};

/// Extended rename result carrying the count of `[[wikilinks]]` rewritten.
#[derive(Debug, Serialize, PartialEq)]
pub struct RenameResultWithLinks {
    pub old_rel: String,
    pub new_rel: String,
    pub links_rewritten: usize,
}

/// Internal result of a serialized rename + link-rewrite pass.
pub(super) struct RenameOutcome {
    pub(super) old_rel: String,
    pub(super) new_rel: String,
    pub(super) links_touched: usize,
    pub(super) refs: Vec<String>,
}

/// Vault-wide filesystem info surfaced to the frontend: whether the open
/// vault lives on a case-insensitive filesystem.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultFsInfo {
    pub case_insensitive: bool,
}

/// Re-read the currently open vault's tree.
#[tauri::command]
pub fn read_vault_tree(state: State<AppState>) -> Result<Vec<FileNode>, VaultError> {
    let guard = state.vault_root.lock().unwrap();
    let root = guard.as_ref().ok_or(VaultError::NoVault)?;
    fsio::read_tree(root)
}

/// Read a file's contents.
#[tauri::command]
pub fn read_file(rel: String, state: State<AppState>) -> Result<String, VaultError> {
    with_root(&state, |root| fsio::read_file_at(root, &rel))
}

/// File stat for a vault-relative path.
#[tauri::command]
pub fn get_file_stat(rel: String, state: State<AppState>) -> Result<FileStat, VaultError> {
    with_root(&state, |root| fsio::stat_at(root, &rel))
}

/// Vault-wide filesystem info surfaced to the frontend.
#[tauri::command]
pub fn get_vault_fs_info(state: State<AppState>) -> VaultFsInfo {
    VaultFsInfo {
        case_insensitive: *state.case_insensitive.lock().unwrap(),
    }
}

/// Reindex `rel` in the shared metadata cache after a successful write, so
/// backlinks/tags/graph reflect the edit immediately instead of waiting for
/// the debounced watcher — whose own reindex of this exact write is
/// suppressed by `record_write`'s echo window and would otherwise never run.
fn reindex_after_write(state: &State<AppState>, rel: &str) {
    if !rel.ends_with(".md") {
        return;
    }
    let Ok(root) = clone_root(state) else {
        return;
    };
    let _ = state.cache.lock().unwrap().index_path(&root, rel);
}

/// Write/overwrite a file.
#[tauri::command]
pub fn write_file(
    rel: String,
    contents: String,
    mtime_ms: Option<u128>,
    state: State<AppState>,
) -> Result<(), VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        fsio::write_file_at(root, &rel_for_op, &contents, mtime_ms)
    })?;
    reindex_after_write(&state, &rel);
    Ok(())
}

/// Create a new note.
#[tauri::command]
pub fn create_note(
    rel: String,
    contents: String,
    mtime_ms: Option<u128>,
    state: State<AppState>,
) -> Result<FileNode, VaultError> {
    let rel_for_op = rel.clone();
    let node = mutate_and_record(&state, &rel, move |root| {
        fsio::create_note_at(root, &rel_for_op, &contents, mtime_ms)
    })?;
    reindex_after_write(&state, &rel);
    Ok(node)
}

/// Create a new binary attachment (image/audio/video bytes). Byte-array twin
/// of [`create_note`]: same serialized-worker path + watcher-echo suppression,
/// but skips the metadata-cache reindex — attachments aren't `.md`, so they're
/// not in the link/tag/graph cache surface and `reindex_after_write` would
/// early-return on them anyway (kept out for parity clarity, not correctness).
/// Frontend resolves the attachment folder (root/current/subfolder) per
/// `attachment_default_location` config and passes the full vault-relative
/// `rel`; the backend just writes to that path under the containment guard.
#[tauri::command]
pub fn create_attachment(
    rel: String,
    contents: Vec<u8>,
    mtime_ms: Option<u128>,
    state: State<AppState>,
) -> Result<FileNode, VaultError> {
    let rel_for_op = rel.clone();
    let node = mutate_and_record(&state, &rel, move |root| {
        fsio::create_attachment_at(root, &rel_for_op, &contents, mtime_ms)
    })?;
    Ok(node)
}

/// Create a folder.
#[tauri::command]
pub fn create_folder(rel: String, state: State<AppState>) -> Result<FileNode, VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        fsio::create_folder_at(root, &rel_for_op)
    })
}

/// Rename or move an entry.
#[tauri::command]
pub fn rename_entry(
    from: String,
    to: String,
    update_links: Option<bool>,
    state: State<AppState>,
) -> Result<RenameResultWithLinks, VaultError> {
    let do_rewrite = update_links.unwrap_or(true);
    let root = clone_root(&state)?;
    let reindex_root = root.clone();
    let from_for_worker = from.clone();
    let to_for_worker = to.clone();

    let outcome = run_mutation(&state, move || {
        let res = fsio::rename_at(&root, &from_for_worker, &to_for_worker)?;
        let (links_touched, refs) = if do_rewrite {
            // `rewrite_links` reports exactly which files it rewrote as it
            // rewrites them; re-scanning for the old stem afterwards (as this
            // used to) would always come back empty, since every matching
            // file's content has already been rewritten to the new stem by
            // the time a re-scan could run.
            let report = metadata::rewrite_links(&root, &res.old_rel, &res.new_rel).map_err(
                |e| match e {
                    metadata::RewriteError::Io(m) => VaultError::Io(m),
                },
            )?;
            (report.links_touched, report.touched_files)
        } else {
            (0, Vec::new())
        };
        Ok::<_, VaultError>(RenameOutcome {
            old_rel: res.old_rel,
            new_rel: res.new_rel,
            links_touched,
            refs,
        })
    })?;

    record_write(&state, &from);
    record_write(&state, &to);
    {
        let still_same_vault =
            state.vault_root.lock().unwrap().as_deref() == Some(reindex_root.as_path());
        if still_same_vault {
            let cache = Arc::clone(&state.cache);
            // Re-key the renamed file's own cache entry (content unchanged,
            // only its path moved) so backlinks/tags for it stay resolvable
            // under the new path instead of only refreshing on the next
            // full-vault reopen.
            cache
                .lock()
                .unwrap()
                .rename_path(&outcome.old_rel, &outcome.new_rel);
            for rel in &outcome.refs {
                record_write(&state, rel);
                let mut c = cache.lock().unwrap();
                let _ = c.index_path(&reindex_root, rel);
            }
        } else {
            eprintln!(
                "[rename_entry] vault changed mid-rename; skipping cache reindex for {} touched file(s)",
                outcome.refs.len()
            );
        }
    }
    Ok(RenameResultWithLinks {
        old_rel: outcome.old_rel,
        new_rel: outcome.new_rel,
        links_rewritten: outcome.links_touched,
    })
}

/// Delete an entry.
#[tauri::command]
pub fn delete_entry(rel: String, mode: String, state: State<AppState>) -> Result<(), VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        fsio::delete_at(root, &rel_for_op, &mode)
    })?;
    // Purge the cache: the exact path (a deleted note) and, for a deleted
    // folder, every entry nested under it — otherwise their backlinks/tags
    // linger in the cache indefinitely (worse than merely stale: the files no
    // longer exist to ever refresh the entry).
    {
        let mut cache = state.cache.lock().unwrap();
        let prefix = format!("{rel}/");
        let stale: Vec<String> = cache
            .files
            .keys()
            .filter(|p| **p == rel || p.starts_with(&prefix))
            .cloned()
            .collect();
        for p in stale {
            cache.remove_path(&p);
        }
    }
    Ok(())
}
