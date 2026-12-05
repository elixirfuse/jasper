//! Tauri commands for the File Recovery core plugin (see `crate::recovery`).
//! `snapshot_hook` is called from `write_file` (throttled) and `delete_entry`
//! (forced pre-image) so history accrues without any frontend involvement.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager, State};

use super::helpers::with_root;
use crate::plugins::load_core_plugins;
use crate::recovery::{self, RecoverySettings, SnapshotFileInfo, SnapshotInfo};
use crate::{fsio, save_global, AppState, VaultError};

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// `<app_config_dir>/file-recovery/<vault_id>`, or None with no valid vault.
fn base_dir(app: &AppHandle, state: &State<AppState>) -> Option<PathBuf> {
    let vault_id = state.active_vault_id()?;
    if !recovery::valid_vault_id(&vault_id) {
        return None;
    }
    let dir = app.path().app_config_dir().ok()?;
    Some(dir.join("file-recovery").join(vault_id))
}

fn settings(state: &State<AppState>) -> RecoverySettings {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.file_recovery.clamped()
}

/// Best-effort snapshot of `content` for a markdown `rel`. Never fails the
/// caller's write: snapshot errors are logged only.
pub(crate) fn snapshot_hook(
    app: &AppHandle,
    state: &State<AppState>,
    rel: &str,
    content: &str,
    force: bool,
) {
    if !rel.ends_with(".md") {
        return;
    }
    let Some(root) = state.vault_root() else {
        return;
    };
    if load_core_plugins(&root).get("file-recovery") == Some(&false) {
        return;
    }
    let Some(base) = base_dir(app, state) else {
        return;
    };
    if let Err(e) = recovery::snapshot(&base, rel, content, now_ms(), settings(state), force) {
        eprintln!("[recovery] snapshot of {rel} failed: {e}");
    }
}

#[tauri::command]
pub fn get_file_recovery_settings(state: State<AppState>) -> RecoverySettings {
    settings(&state)
}

#[tauri::command]
pub fn set_file_recovery_settings(
    app: AppHandle,
    state: State<AppState>,
    settings: RecoverySettings,
) -> Result<RecoverySettings, VaultError> {
    let clamped = settings.clamped();
    let snapshot = {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.file_recovery = clamped;
        cfg.clone()
    };
    save_global(&app, &snapshot).map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(clamped)
}

#[tauri::command]
pub fn list_recovery_files(app: AppHandle, state: State<AppState>) -> Vec<SnapshotFileInfo> {
    base_dir(&app, &state)
        .map(|b| recovery::list_files(&b, now_ms(), settings(&state)))
        .unwrap_or_default()
}

#[tauri::command]
pub fn list_file_snapshots(
    app: AppHandle,
    state: State<AppState>,
    rel: String,
) -> Vec<SnapshotInfo> {
    base_dir(&app, &state)
        .map(|b| recovery::list_snapshots(&b, &rel))
        .unwrap_or_default()
}

/// `ts` travels as u64: JS numbers are exact to 2^53 and epoch-ms is ~2^41.
#[tauri::command]
pub fn read_file_snapshot(
    app: AppHandle,
    state: State<AppState>,
    rel: String,
    ts: u64,
) -> Result<String, VaultError> {
    let base = base_dir(&app, &state).ok_or(VaultError::NoVault)?;
    recovery::read_snapshot(&base, &rel, u128::from(ts)).map_err(|e| VaultError::Io(e.to_string()))
}

/// Restore a snapshot over the live file. The current content is force-
/// snapshotted first, so a restore is itself undoable from the history.
#[tauri::command]
pub fn restore_file_snapshot(
    app: AppHandle,
    state: State<AppState>,
    rel: String,
    ts: u64,
) -> Result<(), VaultError> {
    let base = base_dir(&app, &state).ok_or(VaultError::NoVault)?;
    let content = recovery::read_snapshot(&base, &rel, u128::from(ts))
        .map_err(|e| VaultError::Io(e.to_string()))?;
    if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, &rel)) {
        snapshot_hook(&app, &state, &rel, &current, true);
    }
    super::fs::write_file(rel, content, None, app.clone(), state)
}

#[tauri::command]
pub fn clear_file_recovery(app: AppHandle, state: State<AppState>) -> Result<(), VaultError> {
    let base = base_dir(&app, &state).ok_or(VaultError::NoVault)?;
    recovery::clear_all(&base).map_err(|e| VaultError::Io(e.to_string()))
}
