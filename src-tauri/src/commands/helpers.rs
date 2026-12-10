use crate::session::VaultSession;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Instant;
use tauri::{AppHandle, Manager};

use crate::{
    fsio, hotkeys, metadata, save_global, start_vault_watcher, types_config, vault_config,
    workspace, FileNode, VaultError,
};

/// Lock the vault root and run a closure against it; `NoVault` if none open.
pub(crate) fn with_root<T>(
    state: &VaultSession,
    f: impl FnOnce(&Path) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    f(&root)
}

/// Helper to clone the current vault root.
pub(crate) fn clone_root(state: &VaultSession) -> Result<PathBuf, VaultError> {
    state.vault_root().ok_or(VaultError::NoVault)
}

/// Index notes written by a bulk import once (O(N) index + ONE link
/// recompute), since their own watcher events were echo-suppressed. Skipped
/// when the window has since switched to another vault.
pub(crate) fn index_written(state: &VaultSession, root: &Path, written: &[String]) {
    if state.vault_root().as_deref() != Some(root) {
        return;
    }
    let mut c = state.cache.write().unwrap_or_else(|e| e.into_inner());
    let mut any = false;
    for rel in written {
        if rel.ends_with(".md") || rel.ends_with(".canvas") {
            let _ = c.index_path_no_recompute(root, rel);
            any = true;
        }
    }
    if any {
        c.recompute_links();
    }
}

/// Log a file write to suppress the subsequent watcher echo.
/// Prunes stale entries (older than [`crate::ECHO_WINDOW`]) before pushing so
/// the vector is self-bounding even when the watcher fails to spawn (#30).
pub(crate) fn record_write(state: &VaultSession, rel: &str) {
    let mut rw = state.recently_written.lock().unwrap();
    let now = Instant::now();
    rw.retain(|(_, t)| now.duration_since(*t) < crate::ECHO_WINDOW);
    rw.push((rel.to_owned(), now));
}

/// Serialize a filesystem mutation through the worker.
pub(crate) fn run_mutation<T, F>(state: &VaultSession, f: F) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, VaultError> + Send + 'static,
{
    let res = submit_mutation(state, f);
    // Any mutation may have added/removed/renamed files. Invalidate even on
    // Err: a watchdog timeout leaves the op still running on the worker.
    state.file_index.invalidate();
    res
}

/// [`run_mutation`] without the file-index invalidation, for callers that know
/// the single path they touched and refresh the index precisely instead.
fn submit_mutation<T, F>(state: &VaultSession, f: F) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, VaultError> + Send + 'static,
{
    // Clone a cheap `WorkerHandle` out from under the lock and drop the guard
    // immediately, rather than holding `state.mutator` locked for the entire
    // blocking `submit_val` wait below. Holding the outer lock across that
    // wait would mean a second concurrent mutation (or `open_vault_root`'s
    // worker-respawn step) has to wait out the FIRST mutation's entire
    // watchdog window just to even enqueue its own job, turning a single 60s
    // ceiling into a multiple of it for anyone queued behind a slow op.
    let handle = state
        .mutator
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| w.handle())
        .ok_or(VaultError::NoVault)?;
    handle.submit_val(f)
}

/// Serialize a mutation and record a watcher-echo suppression log.
///
/// The echo-suppression entry is written BEFORE the mutation is submitted (#38):
/// the 400ms-debounced watcher event fires relative to the write itself, not our
/// completion time. A slow mutation whose link-rewrite pass takes >~2s would
/// otherwise emit watcher events before the suppression entry existed, causing
/// spurious frontend refreshes. A false suppression for a failed op is harmless
/// (nothing changed on disk).
pub(crate) fn mutate_and_record<T, F>(
    state: &VaultSession,
    rel: &str,
    f: F,
) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce(&Path) -> Result<T, VaultError> + Send + 'static,
{
    let root = clone_root(state)?;
    let rel_str = rel.to_owned();
    record_write(state, &rel_str);
    let root_for_op = root.clone();
    let res = submit_mutation(state, move || f(&root_for_op));
    // Keeps the cached file list when this was a content write to a file that
    // is listed and still exists (autosave), so typing never forces a vault
    // walk; a create/delete/folder op fails that check and invalidates.
    state
        .file_index
        .apply_batch(&root, [("modified", rel_str.as_str())]);
    res
}

/// Build the metadata cache for `root`, falling back to an empty cache on
/// failure. A failed build is non-fatal: callers fall through with an empty
/// cache so `f` sees no links rather than erroring the whole command (matches
/// the original `get_backlinks` behaviour; the watcher warms it on next reindex).
fn build_cache_or_default(root: &Path) -> metadata::MetadataCache {
    metadata::MetadataCache::build(root).unwrap_or_else(|e| {
        eprintln!("[cache] lazy rebuild failed: {e:?}");
        metadata::MetadataCache::default()
    })
}

/// Run a closure against the metadata cache with a WRITE guard, building it
/// lazily if empty. Use for consumers that mutate the cache (draft overlays,
/// index/remove). Read-only consumers should use [`with_cache_read`] so they
/// take a shared guard and don't serialize against each other or the watcher.
pub(crate) fn with_cache<T>(
    state: &VaultSession,
    f: impl FnOnce(&mut metadata::MetadataCache) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = clone_root(state)?;
    let cache = Arc::clone(&state.cache);
    // Poison-tolerant (#11): one panicked handler holding this lock shouldn't
    // turn every later cache access into a panic for the rest of the session.
    let mut guard = cache.write().unwrap_or_else(|e| e.into_inner());
    // While the background build runs, an empty cache is "not indexed yet",
    // not "cold": building here would duplicate it synchronously.
    if guard.files.is_empty() && !state.index.is_indexing() {
        *guard = build_cache_or_default(&root);
    }
    f(&mut guard)
}

/// Run a closure against the metadata cache with a shared READ guard (F10).
/// Read-only consumers (`query_base`, `get_backlinks`, graph/tag reads) take
/// this instead of [`with_cache`] so they no longer serialize against each
/// other or the watcher reindex — only writers block.
///
/// The lazy build-if-empty still needs exclusive access, so this does a
/// double-checked init: take the read guard; only if the cache is empty, drop
/// it, take the write guard, re-check `is_empty()` (a racing reader may already
/// have built it), build, then re-acquire the read guard.
pub(crate) fn with_cache_read<T>(
    state: &VaultSession,
    f: impl FnOnce(&metadata::MetadataCache) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = clone_root(state)?;
    // Partial results while the background build runs (indexer module docs);
    // the frontend re-queries on `vault://index-ready`.
    let allow_build = !state.index.is_indexing();
    read_or_build_cache(&state.cache, &root, allow_build, f)
}

/// Shared read-guard + double-checked lazy build, split out from
/// [`with_cache_read`] so it can be unit-tested without a Tauri `State`.
fn read_or_build_cache<T>(
    cache: &RwLock<metadata::MetadataCache>,
    root: &Path,
    allow_build: bool,
    f: impl FnOnce(&metadata::MetadataCache) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    {
        let guard = cache.read().unwrap_or_else(|e| e.into_inner());
        if !guard.files.is_empty() || !allow_build {
            return f(&guard);
        }
    }
    {
        let mut w = cache.write().unwrap_or_else(|e| e.into_inner());
        if w.files.is_empty() {
            *w = build_cache_or_default(root);
        }
    }
    let guard = cache.read().unwrap_or_else(|e| e.into_inner());
    f(&guard)
}

/// Main logic for resolving and warming up state for a newly-opened vault.
pub(crate) fn open_vault_root(
    path: &str,
    state: &VaultSession,
    app: &AppHandle,
) -> Result<(PathBuf, Vec<FileNode>, bool), VaultError> {
    let canonical = PathBuf::from(path).canonicalize()?;
    if !canonical.is_dir() {
        return Err(VaultError::InvalidPath("not a directory".into()));
    }
    let tree = fsio::read_tree(&canonical)?;

    // The metadata index is built in the background once the vault is open
    // (indexer module): it used to be built right here, synchronously, on the
    // main thread, blocking first paint for the whole vault. Begin the new
    // generation BEFORE resetting the cache so a previous vault's in-flight
    // build can never write into this vault's cache.
    let index_gen = state.index.begin();
    *state.cache.write().unwrap_or_else(|e| e.into_inner()) = metadata::MetadataCache::default();

    // Load the per-vault config (EH-0015 §2): seed `.jasper/appearance.json`
    // with defaults on first open (lifting any legacy global accent/font for a
    // one-time-per-INSTALLATION upgrade — gated by `legacy_appearance_migrated`
    // so it doesn't keep re-lifting stale values into every future new vault),
    // then load+merge appearance+app into the active config. A load failure is
    // non-fatal: `inject_defaults` still gives the UI sane defaults rather than
    // a bare empty map (which would otherwise be indistinguishable from "no
    // vault open" to `get_vault_config`/`set_vault_config`).
    //
    // A temporary vault ("open file from outside the vault") skips the seed and
    // the one-time legacy lift entirely: seeding would create `.jasper/` in an
    // arbitrary user folder just because one file was opened from it.
    let (already_migrated, is_temporary) = {
        let cfg = state.config.lock().unwrap();
        let canon_str = canonical.to_string_lossy();
        let temp = cfg
            .vaults
            .values()
            .any(|e| e.temporary && e.path == canon_str);
        (cfg.legacy_appearance_migrated, temp)
    };
    let legacy = if already_migrated || is_temporary {
        None
    } else {
        legacy_appearance_map(app)
    };
    if !is_temporary {
        if let Err(e) = vault_config::seed_defaults(&canonical, legacy.as_ref()) {
            eprintln!("[vault] config seed failed: {e:?}");
        }
    }
    if !already_migrated && !is_temporary {
        let mut cfg = state.config.lock().unwrap();
        cfg.legacy_appearance_migrated = true;
        if let Err(e) = save_global(app, &cfg) {
            eprintln!("[vault] legacy-migration flag persist failed: {e:?}");
        }
    }
    let new_cfg = vault_config::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] config load failed: {e:?}");
        let mut defaults = serde_json::Map::new();
        vault_config::inject_defaults(&mut defaults);
        defaults
    });
    *state.active_vault_config.lock().unwrap() = new_cfg;
    state.pending_vault_config.lock().unwrap().clear();

    // Load the per-vault hotkey map (EH-0016): defaults merged with any
    // `.jasper/hotkeys.json` overrides. A load failure is non-fatal — the
    // code-side defaults stay in place so keybindings keep working.
    let new_hk = hotkeys::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] hotkeys load failed: {e:?}");
        hotkeys::default_hotkeys()
    });
    *state.active_hotkeys.lock().unwrap() = new_hk;

    // Load the per-vault workspace split-tree (EH-0013): the saved pane/tab
    // layout, or a fresh single empty leaf if none was ever saved. A load
    // failure is non-fatal — the vault still opens with an empty layout.
    let new_ws = workspace::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] workspace load failed: {e:?}");
        workspace::WorkspaceState::default_tree()
    });
    *state.active_workspace.lock().unwrap() = new_ws;

    // Load the per-vault frontmatter property-type registry (EH-0006/EH-0015):
    // `.jasper/types.json`, or an empty map if none was ever saved. A load
    // failure is non-fatal — the vault still opens with an empty registry.
    let new_types = types_config::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] types config load failed: {e:?}");
        serde_json::Map::new()
    });
    *state.active_types_config.lock().unwrap() = new_types;

    // Retarget the watcher: drop the old one (stops watching previous root)
    // and spin up a new debounced watcher on the new root, sharing the cache,
    // the active config, the active hotkeys, and the active workspace (for
    // hot-reload).
    let rw_arc = Arc::clone(&state.recently_written);
    let cache_arc = Arc::clone(&state.cache);
    let cfg_arc = Arc::clone(&state.active_vault_config);
    let pending_arc = Arc::clone(&state.pending_vault_config);
    let hk_arc = Arc::clone(&state.active_hotkeys);
    let ws_arc = Arc::clone(&state.active_workspace);
    let ty_arc = Arc::clone(&state.active_types_config);
    let new_watcher = start_vault_watcher(
        canonical.clone(),
        app.clone(),
        state.label.clone(),
        rw_arc,
        cache_arc,
        cfg_arc,
        pending_arc,
        hk_arc,
        ws_arc,
        ty_arc,
        Arc::clone(&state.file_index),
    );
    {
        let mut w = state.watcher.lock().unwrap();
        if new_watcher.is_none() {
            eprintln!(
                "[vault] watcher failed to start for {} — filesystem events will not be surfaced",
                canonical.display()
            );
        }
        *w = new_watcher; // old watcher dropped here, watch stopped
    }

    // Probe case-insensitivity once (cheap, self-cleaning) so later cards and
    // the get_vault_fs_info command can expose it. Best-effort → false.
    // Returned to the caller, which publishes it in the atomic identity swap
    // (the session token is minted there too); until that publish, no vault
    // identity is visible, so a stale jasper-vault:// URL 503s.
    let insensitive = fsio::probe_case_insensitive(&canonical);

    // (Re)spawn the per-vault mutation worker. Dropping the previous one joins
    // its thread, ensuring in-flight mutations from the prior vault drain and
    // the worker stops cleanly before we start a fresh one.
    {
        let mut m = state.mutator.lock().unwrap();
        *m = Some(crate::FsioWorker::spawn());
    }

    // Kick off the background index build (reads only under `canonical`).
    crate::indexer::spawn_build(
        app.clone(),
        state.label.clone(),
        canonical.clone(),
        index_gen,
        Arc::clone(&state.cache),
        Arc::clone(&state.index),
    );

    Ok((canonical, tree, insensitive))
}

/// Best-effort one-time lift of pre-card global appearance values
/// (`accent_color`/`font_size`) from `jasper.json` or the legacy `settings.json`,
/// so the first-opened vault's `.jasper/appearance.json` preserves the user's
/// existing look. Returns `None` when nothing legacy is found.
fn legacy_appearance_map(app: &AppHandle) -> Option<serde_json::Map<String, serde_json::Value>> {
    use serde_json::Value;
    let dir = app.path().app_config_dir().ok()?;
    let candidates = [dir.join("jasper.json"), dir.join("settings.json")];
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let accent = v.get("accent_color").filter(|v| !v.is_null()).cloned();
        let font = v.get("font_size").filter(|v| !v.is_null()).cloned();
        if accent.is_some() || font.is_some() {
            let mut m = serde_json::Map::new();
            if let Some(a) = accent {
                m.insert("accent_color".into(), a);
            }
            if let Some(f) = font {
                m.insert("font_size".into(), f);
            }
            return Some(m);
        }
    }
    None
}

/// Shared flush body used by [`save_vault_config`] and [`close_vault`].
pub(crate) fn flush_vault_config(state: &VaultSession) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    if state.active_vault_is_temporary() {
        // Temporary vault: keep edits in memory only, never create `.jasper/`
        // in the user's folder (see `AppState::active_vault_is_temporary`).
        return Ok(());
    }
    let snapshot = state.active_vault_config.lock().unwrap().clone();
    record_write(state, ".jasper/appearance.json");
    record_write(state, ".jasper/app.json");
    let to_save = snapshot.clone();
    run_mutation(state, move || {
        vault_config::split_save(&root, &to_save).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    // Only after a successful write: a failed flush leaves the edits pending.
    crate::pending_config::clear_flushed(
        &mut state.pending_vault_config.lock().unwrap(),
        &snapshot,
    );
    Ok(())
}

/// Shared flush body used by [`save_hotkeys`] and [`close_vault`].
pub(crate) fn flush_hotkeys(state: &VaultSession) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    if state.active_vault_is_temporary() {
        // Temporary vault: keep edits in memory only, never create `.jasper/`
        // in the user's folder (see `AppState::active_vault_is_temporary`).
        return Ok(());
    }
    let snapshot = state.active_hotkeys.lock().unwrap().clone();
    record_write(state, ".jasper/hotkeys.json");
    run_mutation(state, move || {
        hotkeys::save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    Ok(())
}

/// Shared flush body used by [`save_workspace`] and [`close_vault`].
pub(crate) fn flush_workspace(state: &VaultSession) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    if state.active_vault_is_temporary() {
        // Temporary vault: keep edits in memory only, never create `.jasper/`
        // in the user's folder (see `AppState::active_vault_is_temporary`).
        return Ok(());
    }
    let snapshot = state.active_workspace.lock().unwrap().clone();
    record_write(state, ".jasper/workspace.json");
    run_mutation(state, move || {
        workspace::save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    Ok(())
}

/// Shared flush body used by [`save_types_config`] and [`close_vault`].
///
/// [`save_types_config`]: crate::commands::save_types_config
/// [`close_vault`]: crate::commands::close_vault
pub(crate) fn flush_types_config(state: &VaultSession) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    if state.active_vault_is_temporary() {
        // Temporary vault: keep edits in memory only, never create `.jasper/`
        // in the user's folder (see `AppState::active_vault_is_temporary`).
        return Ok(());
    }
    let snapshot = state.active_types_config.lock().unwrap().clone();
    record_write(state, ".jasper/types.json");
    run_mutation(state, move || {
        types_config::save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    Ok(())
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_or_build_warms_empty_cache_under_read_path() {
        // F10: with_cache_read serves reads under a shared guard but must still
        // lazily build a cold (empty) cache via the double-checked write path.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("A.md"), "see [[B]]\n").unwrap();
        std::fs::write(root.join("B.md"), "hi\n").unwrap();

        let cache = RwLock::new(metadata::MetadataCache::default());
        assert!(cache.read().unwrap().files.is_empty());

        // First read on an empty cache builds it under the read path.
        let n = read_or_build_cache(&cache, &root, true, |c| Ok(c.files.len())).unwrap();
        assert_eq!(n, 2, "read path should have built the 2-file cache");
        assert!(
            !cache.read().unwrap().files.is_empty(),
            "cache stays warm after the lazy build"
        );

        // Second read hits the fast path (already warm) and resolves links.
        let has_bl = read_or_build_cache(&cache, &root, true, |c| {
            Ok(c.backlinks("B.md").iter().any(|b| b.source_path == "A.md"))
        })
        .unwrap();
        assert!(has_bl, "warm cache resolves the A->B backlink");
    }

    #[test]
    fn read_while_indexing_serves_partial_without_building() {
        // Background build in flight (allow_build = false): an empty cache is
        // returned as-is (partial result) instead of a duplicate sync build.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("A.md"), "see [[B]]\n").unwrap();
        std::fs::write(root.join("B.md"), "hi\n").unwrap();

        let cache = RwLock::new(metadata::MetadataCache::default());
        let n =
            read_or_build_cache(&cache, &root, false, |c| Ok(c.backlinks("B.md").len())).unwrap();
        assert_eq!(n, 0, "no backlinks yet while indexing");
        assert!(
            cache.read().unwrap().files.is_empty(),
            "reader must not build the cache while the background build runs"
        );
    }
}
