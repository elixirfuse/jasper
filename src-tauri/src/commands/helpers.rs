use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tauri::{AppHandle, Manager, State};

use crate::{
    fsio, hotkeys, metadata, save_global, start_vault_watcher, types_config, vault_config,
    workspace, AppState, FileNode, VaultError,
};

/// Lock the vault root and run a closure against it; `NoVault` if none open.
pub(crate) fn with_root<T>(
    state: &State<AppState>,
    f: impl FnOnce(&Path) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    f(&root)
}

/// Helper to clone the current vault root.
pub(crate) fn clone_root(state: &State<AppState>) -> Result<PathBuf, VaultError> {
    state.vault_root().ok_or(VaultError::NoVault)
}

/// Log a file write to suppress the subsequent watcher echo.
/// Prunes stale entries (older than [`crate::ECHO_WINDOW`]) before pushing so
/// the vector is self-bounding even when the watcher fails to spawn (#30).
pub(crate) fn record_write(state: &State<AppState>, rel: &str) {
    let mut rw = state.recently_written.lock().unwrap();
    let now = Instant::now();
    rw.retain(|(_, t)| now.duration_since(*t) < crate::ECHO_WINDOW);
    rw.push((rel.to_owned(), now));
}

/// Serialize a filesystem mutation through the worker.
pub(crate) fn run_mutation<T, F>(state: &State<AppState>, f: F) -> Result<T, VaultError>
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
    state: &State<AppState>,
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
    let res = run_mutation(state, move || f(&root))?;
    Ok(res)
}

/// Run a closure against the metadata cache. Builds the cache lazily if empty.
pub(crate) fn with_cache<T>(
    state: &State<AppState>,
    f: impl FnOnce(&mut metadata::MetadataCache) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = clone_root(state)?;
    let cache = Arc::clone(&state.cache);
    // Poison-tolerant (#11): one panicked handler holding this lock shouldn't
    // turn every later cache read into a panic for the rest of the session.
    // ponytail: read-only callers (query_base) still take this EXCLUSIVE Mutex
    // for the whole per-file eval+clone, contending with the watcher reindex;
    // migrate the cache to RwLock only if that contention shows up in profiling
    // (the #9 watcher rebuild-threshold removes the dominant bulk-change case).
    let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.files.is_empty() {
        // A failed build is non-fatal: fall through with the empty cache so
        // `f` sees no links rather than erroring the whole command (matches
        // the original `get_backlinks` behaviour, and the watcher will warm
        // the cache on the next reindex regardless).
        let new_cache = metadata::MetadataCache::build(&root).unwrap_or_else(|e| {
            eprintln!("[cache] lazy rebuild failed: {e:?}");
            metadata::MetadataCache::default()
        });
        *guard = new_cache;
    }
    f(&mut guard)
}

/// Main logic for resolving and warming up state for a newly-opened vault.
pub(crate) fn open_vault_root(
    path: &str,
    state: &State<AppState>,
    app: &AppHandle,
) -> Result<(PathBuf, Vec<FileNode>, bool), VaultError> {
    let canonical = PathBuf::from(path).canonicalize()?;
    if !canonical.is_dir() {
        return Err(VaultError::InvalidPath("not a directory".into()));
    }
    let tree = fsio::read_tree(&canonical)?;

    // Build the metadata cache for the newly-opened vault. A failed build is
    // non-fatal (backlinks just report empty until the watcher warms it).
    let new_cache = metadata::MetadataCache::build(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] metadata cache build failed: {e:?}");
        metadata::MetadataCache::default()
    });
    *state.cache.lock().unwrap() = new_cache;

    // Load the per-vault config (EH-0015 §2): seed `.jasper/appearance.json`
    // with defaults on first open (lifting any legacy global accent/font for a
    // one-time-per-INSTALLATION upgrade — gated by `legacy_appearance_migrated`
    // so it doesn't keep re-lifting stale values into every future new vault),
    // then load+merge appearance+app into the active config. A load failure is
    // non-fatal: `inject_defaults` still gives the UI sane defaults rather than
    // a bare empty map (which would otherwise be indistinguishable from "no
    // vault open" to `get_vault_config`/`set_vault_config`).
    let already_migrated = state.config.lock().unwrap().legacy_appearance_migrated;
    let legacy = if already_migrated {
        None
    } else {
        legacy_appearance_map(app)
    };
    if let Err(e) = vault_config::seed_defaults(&canonical, legacy.as_ref()) {
        eprintln!("[vault] config seed failed: {e:?}");
    }
    if !already_migrated {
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
    let hk_arc = Arc::clone(&state.active_hotkeys);
    let ws_arc = Arc::clone(&state.active_workspace);
    let new_watcher = start_vault_watcher(
        canonical.clone(),
        app.clone(),
        rw_arc,
        cache_arc,
        cfg_arc,
        hk_arc,
        ws_arc,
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
pub(crate) fn flush_vault_config(state: &State<AppState>) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    let snapshot = state.active_vault_config.lock().unwrap().clone();
    record_write(state, ".jasper/appearance.json");
    record_write(state, ".jasper/app.json");
    run_mutation(state, move || {
        vault_config::split_save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    Ok(())
}

/// Shared flush body used by [`save_hotkeys`] and [`close_vault`].
pub(crate) fn flush_hotkeys(state: &State<AppState>) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    let snapshot = state.active_hotkeys.lock().unwrap().clone();
    record_write(state, ".jasper/hotkeys.json");
    run_mutation(state, move || {
        hotkeys::save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    Ok(())
}

/// Shared flush body used by [`save_workspace`] and [`close_vault`].
pub(crate) fn flush_workspace(state: &State<AppState>) -> Result<(), VaultError> {
    let root = clone_root(state)?;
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
pub(crate) fn flush_types_config(state: &State<AppState>) -> Result<(), VaultError> {
    let root = clone_root(state)?;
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
