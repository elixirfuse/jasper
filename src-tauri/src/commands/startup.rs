//! Fast workspace-first startup: background index status + the per-device
//! startup snapshot used to paint chrome before `open_vault` returns.

use crate::session::{Session, VaultSession};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager};

use crate::indexer::IndexProgress;
use crate::startup_snapshot::{self, StartupSnapshot};
use crate::{AppState, FileNode};

/// Startup launch flags surfaced to the frontend at boot.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct StartupFlags {
    pub no_vault_mode: bool,
}

/// Return launch-time flags (such as `--no-vault` / `JASPER_NO_VAULT=1`).
#[tauri::command]
pub fn get_startup_flags(state: tauri::State<AppState>) -> StartupFlags {
    StartupFlags {
        no_vault_mode: state.no_vault_mode.load(Ordering::Relaxed),
    }
}

/// Compute an enlarged window size covering ~90% of the monitor's usable work area.
pub(crate) fn compute_enlarged_window_size(work_w: f64, work_h: f64) -> (f64, f64) {
    if !work_w.is_finite() || !work_h.is_finite() || work_w <= 0.0 || work_h <= 0.0 {
        return (1440.0, 900.0);
    }
    let w = (work_w * 0.90).round().clamp(work_w.min(960.0), work_w);
    let h = (work_h * 0.90).round().clamp(work_h.min(640.0), work_h);
    (w, h)
}

/// Resize `win` to ~90% of the active monitor's usable work area and center it.
pub(crate) fn enlarge_window_to_screen(win: &tauri::WebviewWindow) {
    let monitor = win
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| win.primary_monitor().ok().flatten());
    if let Some(monitor) = monitor {
        let raw_scale = monitor.scale_factor();
        let scale = if raw_scale.is_finite() && raw_scale > 0.0 {
            raw_scale
        } else {
            1.0
        };
        let area = monitor.work_area();
        let origin_x = area.position.x as f64 / scale;
        let origin_y = area.position.y as f64 / scale;
        let work_w = area.size.width as f64 / scale;
        let work_h = area.size.height as f64 / scale;
        let (w, h) = compute_enlarged_window_size(work_w, work_h);
        let _ = win.set_size(LogicalSize::new(w, h));
        let _ = win.set_position(LogicalPosition::new(
            origin_x + ((work_w - w) / 2.0).round(),
            origin_y + ((work_h - h) / 2.0).round(),
        ));
    } else {
        let _ = win.set_size(LogicalSize::new(1440.0, 900.0));
        let _ = win.center();
    }
}

/// Promote the Starter Window into a full-size resizable workspace window when
/// a vault is opened or the user chooses to browse without a vault.
pub(crate) fn promote_starter_window_inner(app: &AppHandle) {
    let Some(win) = app.get_webview_window("starter") else {
        return;
    };
    if !win.is_resizable().unwrap_or(true) {
        let _ = win.set_resizable(true);
        enlarge_window_to_screen(&win);
    }
}

/// [`promote_starter_window_inner`] from any thread.
///
/// It reads window state (`is_resizable`, the monitor), and off the main
/// thread each of those getters blocks until the main thread answers. Vault
/// opens run on the blocking pool, and on exit the main thread waits for the
/// lifecycle gate, so the promote is handed to the main thread instead (where
/// getters are answered inline) and never runs under the gate.
pub(crate) fn promote_starter_window_on_main(app: &AppHandle) {
    let handle = app.clone();
    if let Err(e) = app.run_on_main_thread(move || promote_starter_window_inner(&handle)) {
        eprintln!("[startup] starter promote not dispatched: {e:?}");
    }
}

/// Tauri command wrapper around [`promote_starter_window_inner`].
#[tauri::command]
pub fn promote_starter_window(app: AppHandle) {
    promote_starter_window_inner(&app);
}

/// Current background-index state. The frontend polls this once after
/// `open_vault` (events emitted before its listener existed are not replayed)
/// and otherwise follows `vault://index-progress` / `vault://index-ready`.
/// While `indexing` is true, backlinks/graph/tags/bases return partial results.
#[tauri::command]
pub fn get_index_status(state: Session) -> IndexProgress {
    state.index.progress()
}

/// Per-device cache dir (app LOCAL data: not roamed, not in the vault).
fn snapshot_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_local_data_dir().ok()
}

/// True for a registered, non-temporary vault id.
fn is_registered(state: &VaultSession, vault_id: &str) -> bool {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.vaults.get(vault_id).is_some_and(|e| !e.temporary)
}

/// The validated startup snapshot for `vault_id`, or `None` (none saved,
/// unknown vault, or rejected as malformed/oversize). Needs no open vault:
/// it is read BEFORE `open_vault` so the frontend can paint immediately.
#[tauri::command]
pub fn get_startup_snapshot(
    vault_id: String,
    state: Session,
    app: AppHandle,
) -> Option<StartupSnapshot> {
    if !is_registered(&state, &vault_id) {
        return None;
    }
    startup_snapshot::load(&snapshot_dir(&app)?, &vault_id)
}

/// Best-effort snapshot write after a vault opened (fresh top-level tree +
/// the workspace just loaded from `.jasper/workspace.json`).
pub(crate) fn write_on_open(
    app: &AppHandle,
    state: &VaultSession,
    vault_id: &str,
    tree: &[FileNode],
) {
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
pub(crate) fn refresh_workspace(app: &AppHandle, state: &VaultSession) {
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

#[cfg(test)]
mod tests {
    use super::compute_enlarged_window_size;

    #[test]
    fn compute_enlarged_window_size_scales_and_clamps() {
        // Standard 1080p / Retina logical work area -> 90%
        assert_eq!(
            compute_enlarged_window_size(1920.0, 1080.0),
            (1728.0, 972.0)
        );
        assert_eq!(compute_enlarged_window_size(1440.0, 900.0), (1296.0, 810.0));
        // Tiny screen clamps safely within work area without exceeding it
        assert_eq!(compute_enlarged_window_size(800.0, 600.0), (800.0, 600.0));
        // Zero / NaN / negative inputs fall back to default 1440x900
        assert_eq!(compute_enlarged_window_size(0.0, 900.0), (1440.0, 900.0));
        assert_eq!(compute_enlarged_window_size(1440.0, -10.0), (1440.0, 900.0));
        assert_eq!(
            compute_enlarged_window_size(f64::NAN, 900.0),
            (1440.0, 900.0)
        );
    }
}
