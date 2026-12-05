//! Fast workspace-first startup: background index status + the per-device
//! startup snapshot used to paint chrome before `open_vault` returns.

use std::path::PathBuf;
use tauri::{AppHandle, Manager, State};

use crate::indexer::IndexProgress;
use crate::startup_snapshot::{self, StartupSnapshot};
use crate::{AppState, FileNode};

/// Current background-index state. The frontend polls this once after
/// `open_vault` (events emitted before its listener existed are not replayed)
/// and otherwise follows `vault://index-progress` / `vault://index-ready`.
/// While `indexing` is true, backlinks/graph/tags/bases return partial results.
#[tauri::command]
pub fn get_index_status(state: State<AppState>) -> IndexProgress {
    state.index.progress()
}

/// Per-device cache dir (app LOCAL data: not roamed, not in the vault).
fn snapshot_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok()
}

/// True for a registered, non-temporary vault id.
fn is_registered(state: &AppState, vault_id: &str) -> bool {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.vaults.get(vault_id).is_some_and(|e| !e.temporary)
}

/// The validated startup snapshot for `vault_id`, or `None` (none saved,
/// unknown vault, or rejected as malformed/oversize). Needs no open vault:
/// it is read BEFORE `open_vault` so the frontend can paint immediately.
#[tauri::command]
pub fn get_startup_snapshot(
    vault_id: String,
    state: State<AppState>,
    app: AppHandle,
) -> Option<StartupSnapshot> {
    if !is_registered(&state, &vault_id) {
        return None;
    }
    startup_snapshot::load(&snapshot_dir(&app)?, &vault_id)
}

/// Best-effort snapshot write after a vault opened (fresh top-level tree +
/// the workspace just loaded from `.jasper/workspace.json`).
pub(crate) fn write_on_open(app: &AppHandle, state: &AppState, vault_id: &str, tree: &[FileNode]) {
    if !is_registered(state, vault_id) {
        return;
    }
    let Some(dir) = snapshot_dir(app) else { return };
    let ws = state
        .active_workspace
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let snap = startup_snapshot::from_parts(tree, &ws);
    if let Err(e) = startup_snapshot::save(&dir, vault_id, &snap) {
        eprintln!("[startup-snapshot] write failed: {e}");
    }
}

/// Best-effort refresh of the snapshot's layout after a workspace save,
/// keeping the tree from the last open (re-walking the vault here would put a
/// full tree read on every debounced layout change).
pub(crate) fn refresh_workspace(app: &AppHandle, state: &AppState) {
    let Some(vault_id) = state.active_vault_id() else {
        return;
    };
    if !is_registered(state, &vault_id) {
        return;
    }
    let Some(dir) = snapshot_dir(app) else { return };
    let Some(mut snap) = startup_snapshot::load(&dir, &vault_id) else {
        return; // written on next open
    };
    let ws = state
        .active_workspace
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    snap.workspace = startup_snapshot::from_parts(&[], &ws).workspace;
    if let Err(e) = startup_snapshot::save(&dir, &vault_id, &snap) {
        eprintln!("[startup-snapshot] refresh failed: {e}");
    }
}

/// Drop a removed/pruned vault's snapshot (it lists top-level names).
pub(crate) fn delete_snapshot(app: &AppHandle, vault_id: &str) {
    if let Some(dir) = snapshot_dir(app) {
        startup_snapshot::delete(&dir, vault_id);
    }
}
