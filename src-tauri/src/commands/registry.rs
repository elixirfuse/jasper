use serde::Serialize;
use std::path::PathBuf;
use tauri::{AppHandle, State};

use super::helpers::{flush_hotkeys, flush_vault_config, flush_workspace, now_ms, open_vault_root};
use crate::{
    config, delete_window_state, new_vault_id, save_global, AppState, FileNode, SettingsError,
    VaultEntry, VaultError,
};

/// One registry entry surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultRegistryView {
    pub id: String,
    pub path: String,
    pub ts: u64,
    pub open: bool,
}

impl From<(&String, &VaultEntry)> for VaultRegistryView {
    fn from((id, e): (&String, &VaultEntry)) -> Self {
        VaultRegistryView {
            id: id.clone(),
            path: e.path.clone(),
            ts: e.ts,
            open: e.open,
        }
    }
}

/// Result of [`add_vault`]: the (possibly dedup-resolved) id and its path.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AddVaultResult {
    pub id: String,
    pub path: String,
}

/// Legacy open-by-path command. Kept for back-compat.
///
/// Registers (or dedups) `path` and sets `active_vault_id` exactly like
/// [`open_vault`] — not just `vault_root` — so the two fields stay in sync.
/// A prior version only set `vault_root`, which left `active_vault_id` at
/// whatever it was before (often `None`); [`close_vault`]'s entire cleanup
/// body is gated on `active_vault_id` being `Some`, so that desync made
/// `close_vault` silently no-op (no flush, no watcher/mutator teardown) after
/// this legacy path was used.
#[tauri::command]
pub fn set_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let (canonical, tree) = open_vault_root(&path, &state, &app)?;
    let canon_str = canonical.to_string_lossy().into_owned();
    let id = {
        let mut cfg = state.config.lock().unwrap();
        let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[set_vault] persist failed: {e:?}");
        }
        id
    };
    *state.vault_root.lock().unwrap() = Some(canonical);
    *state.active_vault_id.lock().unwrap() = Some(id);
    Ok(tree)
}

/// Register a vault directory. Dedups by canonical path.
#[tauri::command]
pub fn add_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<AddVaultResult, SettingsError> {
    let canonical = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| SettingsError::Io(e.to_string()))?;
    if !canonical.is_dir() {
        return Err(SettingsError::Io("not a directory".into()));
    }
    let canon_str = canonical.to_string_lossy().into_owned();

    let mut cfg = state.config.lock().unwrap();
    let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
    save_global(&app, &cfg)?;
    Ok(AddVaultResult {
        id,
        path: canon_str,
    })
}

/// Remove a vault from the registry by id.
#[tauri::command]
pub fn remove_vault(
    id: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<bool, SettingsError> {
    let removed = {
        let mut cfg = state.config.lock().unwrap();
        let r = config::remove_vault_id(&mut cfg, &id);
        if r {
            save_global(&app, &cfg)?;
        }
        r
    };
    if removed {
        let _ = delete_window_state(&app, &id);
    }
    Ok(removed)
}

/// List all registered vaults.
#[tauri::command]
pub fn list_vaults(state: State<AppState>) -> Vec<VaultRegistryView> {
    state
        .config
        .lock()
        .unwrap()
        .vaults
        .iter()
        .map(VaultRegistryView::from)
        .collect()
}

/// Open a vault by id (preferred) or path.
#[tauri::command]
pub fn open_vault(
    id_or_path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let (id, canon_str) = {
        let cfg = state.config.lock().unwrap();
        match config::resolve_vault(&cfg, &id_or_path) {
            Some((id, entry)) => (id, entry.path),
            None => return Err(VaultError::NotFound),
        }
    };

    let (canonical, tree) = open_vault_root(&canon_str, &state, &app)?;
    *state.vault_root.lock().unwrap() = Some(canonical);
    *state.active_vault_id.lock().unwrap() = Some(id.clone());

    {
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[open_vault] persist failed: {e:?}");
        }
    }
    Ok(tree)
}

/// Close the currently-open vault.
#[tauri::command]
pub fn close_vault(state: State<AppState>, app: AppHandle) -> Result<(), SettingsError> {
    let id_opt = state.active_vault_id.lock().unwrap().clone();
    if let Some(id) = id_opt {
        if let Err(e) = flush_vault_config(&state) {
            eprintln!("[close_vault] config flush failed: {e:?}");
        }
        if let Err(e) = flush_hotkeys(&state) {
            eprintln!("[close_vault] hotkeys flush failed: {e:?}");
        }
        if let Err(e) = flush_workspace(&state) {
            eprintln!("[close_vault] workspace flush failed: {e:?}");
        }
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = false;
        }
        save_global(&app, &cfg)?;
        drop(cfg);

        *state.vault_root.lock().unwrap() = None;
        *state.active_vault_id.lock().unwrap() = None;
        *state.active_vault_config.lock().unwrap() = serde_json::Map::new();
        *state.case_insensitive.lock().unwrap() = false;
        *state.watcher.lock().unwrap() = None;
        *state.mutator.lock().unwrap() = None;
        // Rotate the session token so a still-referenced jasper-vault:// URL
        // from the just-closed vault 403s instead of resolving against
        // whatever vault opens next.
        *state.session_token.lock().unwrap() = crate::new_session_token();
    }
    Ok(())
}
