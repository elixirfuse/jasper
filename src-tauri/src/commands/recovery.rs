//! Tauri commands for the File Recovery core plugin (see `crate::recovery`).
//! `snapshot_hook` is called from `write_file` (throttled) and `delete_entry`
//! (forced pre-image) so history accrues without any frontend involvement.

use crate::session::{Session, VaultSession};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tauri::{AppHandle, Manager};

use super::helpers::{mutate_and_record, with_root, VaultStamp};
use crate::plugins::load_core_plugins;
use crate::recovery::{self, RecoverySettings, SnapshotFileInfo, SnapshotInfo};
use crate::{fsio, VaultError};

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// `<app_config_dir>/file-recovery/<vault_id>`, or None with no valid vault.
fn base_dir(app: &AppHandle, state: &VaultSession) -> Option<PathBuf> {
    base_dir_for(app, &state.active_vault_id()?)
}

fn base_dir_for(app: &AppHandle, vault_id: &str) -> Option<PathBuf> {
    recovery_base(&app.path().app_config_dir().ok()?, vault_id)
}

/// The history folder of vault `vault_id` under `config_dir`.
fn recovery_base(config_dir: &std::path::Path, vault_id: &str) -> Option<PathBuf> {
    recovery::valid_vault_id(vault_id).then(|| config_dir.join("file-recovery").join(vault_id))
}

fn settings(state: &VaultSession) -> RecoverySettings {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.file_recovery.clamped()
}

/// Best-effort snapshot of `content` for a markdown `rel`. Never fails the
/// caller's write: snapshot errors are logged only.
///
/// Reads the vault identity NOW: for a pre-image taken right before a
/// mutation. A snapshot taken AFTER a mutation goes through [`snapshot_for`].
pub(crate) fn snapshot_hook(
    app: &AppHandle,
    state: &VaultSession,
    rel: &str,
    content: &str,
    force: bool,
) {
    if let Some(stamp) = VaultStamp::capture(state) {
        snapshot_for(app, state, &stamp, rel, content, force);
    }
}

/// [`snapshot_hook`] into the history of the vault `stamp` was captured in,
/// whatever the window has open by now: `content` is that vault's note.
pub(crate) fn snapshot_for(
    app: &AppHandle,
    state: &VaultSession,
    stamp: &VaultStamp,
    rel: &str,
    content: &str,
    force: bool,
) {
    with_history(app, stamp, rel, |base| {
        recovery::snapshot(base, rel, content, now_ms(), settings(state), force)
    });
}

/// History of one save: the text it `replaced`, and the new `content`.
pub(crate) fn snapshot_save(
    app: &AppHandle,
    state: &VaultSession,
    stamp: &VaultStamp,
    rel: &str,
    replaced: Option<&str>,
    content: &str,
) {
    with_history(app, stamp, rel, |base| {
        recovery::snapshot_save(base, rel, replaced, content, now_ms(), settings(state))
    });
}

/// Run `f` on the history folder of `stamp`'s vault, for a note while the
/// File Recovery plugin is on. A failure is logged only.
fn with_history(
    app: &AppHandle,
    stamp: &VaultStamp,
    rel: &str,
    f: impl FnOnce(&std::path::Path) -> std::io::Result<bool>,
) {
    if !rel.ends_with(".md") || load_core_plugins(&stamp.root).get("file-recovery") == Some(&false)
    {
        return;
    }
    let Some(base) = base_dir_for(app, &stamp.id) else {
        return;
    };
    if let Err(e) = f(&base) {
        eprintln!("[recovery] snapshot of {rel} failed: {e}");
    }
}

#[tauri::command]
pub fn get_file_recovery_settings(state: Session) -> RecoverySettings {
    settings(&state)
}

#[tauri::command]
pub fn set_file_recovery_settings(
    app: AppHandle,
    state: Session,
    settings: RecoverySettings,
) -> Result<RecoverySettings, VaultError> {
    let clamped = settings.clamped();
    {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.file_recovery = clamped;
    }
    crate::config::persist(&app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(clamped)
}

#[tauri::command]
pub fn list_recovery_files(app: AppHandle, state: Session) -> Vec<SnapshotFileInfo> {
    base_dir(&app, &state)
        .map(|b| recovery::list_files(&b, now_ms(), settings(&state)))
        .unwrap_or_default()
}

#[tauri::command]
pub fn list_file_snapshots(app: AppHandle, state: Session, rel: String) -> Vec<SnapshotInfo> {
    base_dir(&app, &state)
        .map(|b| recovery::list_snapshots(&b, &rel))
        .unwrap_or_default()
}

/// `ts` travels as u64: JS numbers are exact to 2^53 and epoch-ms is ~2^41.
#[tauri::command]
pub fn read_file_snapshot(
    app: AppHandle,
    state: Session,
    rel: String,
    ts: u64,
) -> Result<String, VaultError> {
    let base = base_dir(&app, &state).ok_or(VaultError::NoVault)?;
    recovery::read_snapshot(&base, &rel, u128::from(ts)).map_err(|e| VaultError::Io(e.to_string()))
}

/// Restore a snapshot over the live file. The current content is force-
/// snapshotted first, so a restore is itself undoable from the history. A note
/// that was deleted is created again.
#[tauri::command]
pub async fn restore_file_snapshot(
    app: AppHandle,
    state: Session,
    rel: String,
    ts: u64,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let stamp = VaultStamp::capture(&state).ok_or(VaultError::NoVault)?;
        let base = base_dir_for(&app, &stamp.id).ok_or(VaultError::NoVault)?;
        let content = recovery::read_snapshot(&base, &rel, u128::from(ts))
            .map_err(|e| VaultError::Io(e.to_string()))?;
        if let Ok(current) = with_root(&state, |root| fsio::read_file_at(root, &rel)) {
            snapshot_hook(&app, &state, &rel, &current, true);
        }
        let (vault, path, text) = (stamp.root.clone(), rel.clone(), content.clone());
        let replaced = mutate_and_record(&state, &rel, move |root| {
            // The window has switched vaults: do not create the note in this one.
            if root != vault {
                return Err(VaultError::NoVault);
            }
            fsio::restore_note_at(root, &path, &text)
        })?;
        super::fs::reindex_written(&state, &stamp, &rel);
        snapshot_save(&app, &state, &stamp, &rel, replaced.as_deref(), &content);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn clear_file_recovery(app: AppHandle, state: Session) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let base = base_dir(&app, &state).ok_or(VaultError::NoVault)?;
        recovery::clear_all(&base).map_err(|e| VaultError::Io(e.to_string()))
    })
    .await
}
