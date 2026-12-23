use crate::session::{Session, VaultSession};
use serde::Serialize;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

use super::helpers::{
    cache_write_if_current, clone_root, mutate_and_record, record_write, run_mutation, with_root,
    VaultStamp,
};
use crate::{fsio, metadata, FileNode, FileStat, VaultError};

/// Extended rename result carrying the count of `[[wikilinks]]` rewritten.
/// When link rewriting fails partway, the rename itself has already landed on
/// disk — `link_rewrite_error` carries the failure while the rename result is
/// still reported so the frontend can tell the user the truth instead of
/// retrying and hitting `AlreadyExists`.
#[derive(Debug, Serialize, PartialEq)]
pub struct RenameResultWithLinks {
    pub old_rel: String,
    pub new_rel: String,
    pub links_rewritten: usize,
    /// Non-empty when the rename succeeded on disk but link rewriting failed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link_rewrite_error: Option<String>,
}

/// Internal result of a serialized rename + link-rewrite pass.
pub(super) struct RenameOutcome {
    pub(super) old_rel: String,
    pub(super) new_rel: String,
    pub(super) links_touched: usize,
    pub(super) refs: Vec<String>,
    /// Non-fatal error from the link-rewrite pass (rename already landed).
    pub(super) rewrite_err: Option<String>,
}

/// Vault-wide filesystem info surfaced to the frontend: whether the open
/// vault lives on a case-insensitive filesystem, and whether changes made
/// outside the app are noticed (`false` when the watcher could not start).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultFsInfo {
    pub case_insensitive: bool,
    pub watched: bool,
}

/// Re-read the currently open vault's tree. `sort` is the file explorer's
/// sort mode; absent means the default name order.
#[tauri::command]
pub async fn read_vault_tree(
    state: Session,
    sort: Option<fsio::TreeSort>,
) -> Result<Vec<FileNode>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let root = state.vault_root().ok_or(VaultError::NoVault)?;
        fsio::read_tree_sorted(&root, sort.unwrap_or_default())
    })
    .await
}

/// Read a file's contents.
#[tauri::command]
pub async fn read_file(rel: String, state: Session) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| fsio::read_file_at(root, &rel))
    })
    .await
}

/// File stat for a vault-relative path.
#[tauri::command]
pub async fn get_file_stat(rel: String, state: Session) -> Result<FileStat, VaultError> {
    crate::commands::helpers::blocking(move || with_root(&state, |root| fsio::stat_at(root, &rel)))
        .await
}

/// List ONE vault folder (dot-folders included) for the plugin adapter's
/// `list()`. Read-only; containment, per-entry checks and the entry cap are
/// `fsio::list_dir_at`'s.
#[tauri::command]
pub async fn list_dir(rel: String, state: Session) -> Result<fsio::DirListing, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| fsio::list_dir_at(root, &rel))
    })
    .await
}

/// Vault-wide filesystem info surfaced to the frontend.
#[tauri::command]
pub fn get_vault_fs_info(state: Session) -> VaultFsInfo {
    VaultFsInfo {
        case_insensitive: state.case_insensitive(),
        watched: state
            .watcher
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some(),
    }
}

/// Reindex `rel` in the shared metadata cache after a successful write, so
/// backlinks/tags/graph reflect the edit immediately instead of waiting for
/// the debounced watcher — whose own reindex of this exact write is
/// suppressed by `record_write`'s echo window and would otherwise never run.
///
/// For callers bound to one vault for their whole life (the sync thread's
/// `SessionIo`). A command captures a [`VaultStamp`] BEFORE its mutation and
/// calls [`reindex_written`] instead.
#[cfg(feature = "sync")]
pub(crate) fn reindex_after_write(state: &VaultSession, rel: &str) {
    if let Some(stamp) = VaultStamp::capture(state) {
        reindex_written(state, &stamp, rel);
    }
}

/// [`reindex_after_write`] for the vault the write went to: a no-op once the
/// window has switched vaults (the cache is then another vault's).
pub(crate) fn reindex_written(state: &VaultSession, stamp: &VaultStamp, rel: &str) {
    if !rel.ends_with(".md") && !rel.ends_with(".canvas") {
        return;
    }
    cache_write_if_current(state, stamp, |cache, root| {
        let _ = cache.index_path(root, rel);
    });
}

/// Write/overwrite a file. `expected`: what the caller believes the file holds;
/// the write is refused with `Changed` when it holds something else.
#[tauri::command]
pub async fn write_file(
    rel: String,
    contents: String,
    expected: Option<String>,
    mtime_ms: Option<u128>,
    app: AppHandle,
    state: Session,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        write_file_sync(rel, contents, expected, mtime_ms, &app, &state)
    })
    .await
}

/// Body of [`write_file`], for callers already off the main thread.
pub(crate) fn write_file_sync(
    rel: String,
    contents: String,
    expected: Option<String>,
    mtime_ms: Option<u128>,
    app: &AppHandle,
    state: &VaultSession,
) -> Result<(), VaultError> {
    let rel_for_op = rel.clone();
    // File Recovery: keep the content for the (throttled) post-write snapshots.
    let snap = rel.ends_with(".md").then(|| contents.clone());
    // Before the mutation: the steps after it must act on THIS vault.
    let stamp = VaultStamp::capture(state);
    let replaced = mutate_and_record(state, &rel, move |root| {
        fsio::replace_file_at(root, &rel_for_op, &contents, expected.as_deref(), mtime_ms)
    })?;
    let Some(stamp) = stamp else { return Ok(()) };
    reindex_written(state, &stamp, &rel);
    if let Some(c) = snap {
        super::recovery::snapshot_save(app, state, &stamp, &rel, replaced.as_deref(), &c);
    }
    Ok(())
}

/// Create a new note.
#[tauri::command]
pub async fn create_note(
    rel: String,
    contents: String,
    mtime_ms: Option<u128>,
    state: Session,
) -> Result<FileNode, VaultError> {
    crate::commands::helpers::blocking(move || {
        let rel_for_op = rel.clone();
        let stamp = VaultStamp::capture(&state);
        let node = mutate_and_record(&state, &rel, move |root| {
            fsio::create_note_at(root, &rel_for_op, &contents, mtime_ms)
        })?;
        if let Some(stamp) = &stamp {
            reindex_written(&state, stamp, &rel);
        }
        Ok(node)
    })
    .await
}

/// Create a new binary attachment (image/audio/video bytes). Byte-array twin
/// of [`create_note`]: same serialized-worker path + watcher-echo suppression,
/// but skips the metadata-cache reindex — attachments aren't `.md`, so they're
/// not in the link/tag/graph cache surface and `reindex_after_write` would
/// early-return on them anyway (kept out for parity clarity, not correctness).
/// Frontend resolves the attachment folder (root/current/subfolder) per
/// `attachment_default_location` config and passes the full vault-relative
/// `rel`; the backend just writes to that path under the containment guard.
///
/// #14: the bytes arrive as a RAW IPC body (not a JSON int-array, which
/// serializes a multi-MB paste into a huge, slow JSON string). `rel` rides in a
/// percent-encoded `rel` header so a unicode filename survives the ASCII-only
/// header; it is percent-decoded here with the same helper the protocol handler
/// uses. mtime is intentionally not preserved for a freshly pasted attachment.
///
/// `async` (body on the blocking pool): the bytes and `rel` are copied out of
/// the borrowed request first, then the write waits on the mutation worker.
#[tauri::command]
pub async fn create_attachment(
    request: tauri::ipc::Request<'_>,
    state: Session,
) -> Result<FileNode, VaultError> {
    let contents = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        tauri::ipc::InvokeBody::Json(_) => {
            return Err(VaultError::InvalidPath(
                "create_attachment expects a raw byte body".into(),
            ))
        }
    };
    // Cap attachment size: the bytes are buffered whole (JS ArrayBuffer + this
    // Vec) across IPC, so an unbounded paste is an OOM/UI-freeze vector. 100 MB
    // matches the media-serving cap in `build_vault_response`.
    const MAX_ATTACHMENT_SIZE: usize = 100 * 1024 * 1024;
    if contents.len() > MAX_ATTACHMENT_SIZE {
        return Err(VaultError::InvalidPath(format!(
            "attachment too large: {} bytes (max {MAX_ATTACHMENT_SIZE})",
            contents.len()
        )));
    }
    let rel_encoded = request
        .headers()
        .get("rel")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| VaultError::InvalidPath("create_attachment missing rel header".into()))?;
    let rel = crate::protocol::percent_decode_path(rel_encoded);
    crate::commands::helpers::blocking(move || {
        let rel_for_op = rel.clone();
        mutate_and_record(&state, &rel, move |root| {
            fsio::create_attachment_at(root, &rel_for_op, &contents, None)
        })
    })
    .await
}

/// Create a folder.
#[tauri::command]
pub async fn create_folder(rel: String, state: Session) -> Result<FileNode, VaultError> {
    crate::commands::helpers::blocking(move || {
        let rel_for_op = rel.clone();
        mutate_and_record(&state, &rel, move |root| {
            fsio::create_folder_at(root, &rel_for_op)
        })
    })
    .await
}

/// Read a vault-relative file's raw bytes (binary twin of [`read_file`]).
/// Returns `Vec<u8>` which Tauri serializes as a raw IPC body (not a JSON
/// int-array) — avoids the ~4× serialization blowup a JSON byte array would
/// impose on a multi-MB read. Size-capped at 100 MB (matching the
/// attachment/media cap) to bound memory; larger files need streaming.
///
/// Backs the Obsidian shim's `Vault.readBinary` (obsidian.js) so plugins
/// reading non-text attachments go through the same containment + cap as
/// every other file read, instead of a non-existent `read_binary` command.
#[tauri::command]
pub async fn read_file_binary(rel: String, state: Session) -> Result<Vec<u8>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| fsio::read_file_binary_at(root, &rel))
    })
    .await
}

/// Overwrite an existing file with raw bytes (binary twin of [`write_file`]),
/// for the Obsidian shim's `Vault.modifyBinary`. Takes a RAW IPC body (not a
/// JSON int-array) plus a percent-encoded `rel` header — same contract as
/// [`create_attachment`], but overwrites instead of creating-new-with-suffix.
/// Size-capped at 100 MB to match the attachment write path.
///
/// `async` like [`create_attachment`]: request parts are copied out before
/// the body moves to the blocking pool.
#[tauri::command]
pub async fn write_file_binary(
    request: tauri::ipc::Request<'_>,
    state: Session,
) -> Result<(), VaultError> {
    let contents = match request.body() {
        tauri::ipc::InvokeBody::Raw(bytes) => bytes.clone(),
        tauri::ipc::InvokeBody::Json(_) => {
            return Err(VaultError::InvalidPath(
                "write_file_binary expects a raw byte body".into(),
            ))
        }
    };
    let rel_encoded = request
        .headers()
        .get("rel")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| VaultError::InvalidPath("write_file_binary missing rel header".into()))?;
    let rel = crate::protocol::percent_decode_path(rel_encoded);
    crate::commands::helpers::blocking(move || {
        let rel_for_op = rel.clone();
        // Core does the size cap + containment + exists-gate + atomic write.
        mutate_and_record(&state, &rel, move |root| {
            fsio::write_file_binary_at(root, &rel_for_op, &contents)
        })
    })
    .await
}

/// Rename or move an entry.
#[tauri::command]
pub async fn rename_entry(
    from: String,
    to: String,
    update_links: Option<bool>,
    window: tauri::Window,
    state: Session,
) -> Result<RenameResultWithLinks, VaultError> {
    crate::commands::helpers::blocking(move || {
    let do_rewrite = update_links.unwrap_or(true);
    let root = clone_root(&state)?;
    let reindex_root = root.clone();
    let from_for_worker = from.clone();
    let to_for_worker = to.clone();

    // #38: Record echo-suppression writes BEFORE submitting the mutation so
    // the watcher sees them when the 400ms-debounced event fires. A false
    // suppression for a failed op is harmless. Previously these were after
    // run_mutation, which missed slow rename+rewrite jobs (>~2s).
    record_write(&state, &from);
    record_write(&state, &to);

    let outcome = run_mutation(&state, move || {
        let res = fsio::rename_at(&root, &from_for_worker, &to_for_worker)?;
        let (links_touched, refs, rewrite_err) = if do_rewrite {
            match metadata::rewrite_links(&root, &res.old_rel, &res.new_rel) {
                Ok(report) => {
                    let failed = report.failure_message();
                    (report.links_touched, report.touched_files, failed)
                }
                Err(e) => (0, Vec::new(), Some(format!("link rewrite failed: {e:?}"))),
            }
        } else {
            (0, Vec::new(), None)
        };
        Ok::<_, VaultError>(RenameOutcome {
            old_rel: res.old_rel,
            new_rel: res.new_rel,
            links_touched,
            refs,
            rewrite_err,
        })
    })?;
    {
        let still_same_vault = state.vault_root().as_deref() == Some(reindex_root.as_path());
        if still_same_vault {
            let cache = Arc::clone(&state.cache);
            // Re-key the renamed file's own cache entry (content unchanged,
            // only its path moved) so backlinks/tags for it stay resolvable
            // under the new path instead of only refreshing on the next
            // full-vault reopen.
            cache
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .rename_on_disk(&reindex_root, &outcome.old_rel, &outcome.new_rel);
            for rel in &outcome.refs {
                record_write(&state, rel);
                let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
                let _ = c.index_path(&reindex_root, rel);
            }
        } else {
            eprintln!(
                "[rename_entry] vault changed mid-rename; skipping cache reindex for {} touched file(s)",
                outcome.refs.len()
            );
        }
    }
    // Pop-out windows of this vault show their own tabs of the file. (The
    // calling window re-points its tabs itself; hearing it too is a no-op.)
    if let Some(app_state) = window.try_state::<crate::AppState>() {
        let owner = app_state.owner_label(window.label());
        let payload = crate::watcher::EntryRenamedPayload {
            from: outcome.old_rel.clone(),
            to: outcome.new_rel.clone(),
        };
        let _ = crate::session::emit_to_session(
            window.app_handle(),
            &owner,
            "vault://entry-renamed",
            payload,
        );
    }
    Ok(RenameResultWithLinks {
        old_rel: outcome.old_rel,
        new_rel: outcome.new_rel,
        links_rewritten: outcome.links_touched,
        link_rewrite_error: outcome.rewrite_err,
    })
    })
    .await
}

/// Delete an entry.
#[tauri::command]
pub async fn delete_entry(
    rel: String,
    mode: String,
    app: AppHandle,
    state: Session,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        // File Recovery: force a pre-image snapshot of a note before it is
        // deleted (permanent deletes have no trash to fall back on).
        if rel.ends_with(".md") {
            if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, &rel)) {
                super::recovery::snapshot_hook(&app, &state, &rel, &current, true);
            }
        }
        let rel_for_op = rel.clone();
        let deleted_in = clone_root(&state)?;
        mutate_and_record(&state, &rel, move |root| {
            fsio::delete_at(root, &rel_for_op, &mode)
        })?;
        // Purge the cache: the exact path (a deleted note) and, for a deleted
        // folder, every entry nested under it — otherwise their backlinks/tags
        // linger in the cache indefinitely (worse than merely stale: the files no
        // longer exist to ever refresh the entry). Off the main thread now, so
        // skip it when the window switched vaults meanwhile (another cache).
        if state.vault_root().as_deref() == Some(deleted_in.as_path()) {
            let mut cache = state.cache.write().unwrap_or_else(|e| e.into_inner());
            let prefix = format!("{rel}/");
            let stale: Vec<String> = cache
                .files
                .keys()
                .filter(|p| **p == rel || p.starts_with(&prefix))
                .cloned()
                .collect();
            // Purge without recompute per file, then recompute ONCE (F4): looping
            // remove_path would run the O(total links) recompute + meta orphan-sweep
            // for every deleted entry — O(N) full recomputes for an N-file folder.
            for p in stale {
                cache.remove_path_no_recompute(&p);
            }
            cache.recompute_links();
        }
        Ok(())
    })
    .await
}
