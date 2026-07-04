use tauri::{AppHandle, State};

use super::helpers::{flush_hotkeys, flush_vault_config, flush_workspace};
use crate::{
    hotkeys, save_global, sync_cli_daemon, workspace, AppState, Settings, SettingsError,
    VaultError, VAULT_SCHEME,
};

/// Return the current in-memory global config.
#[tauri::command]
pub fn get_settings(state: State<AppState>) -> Result<Settings, SettingsError> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persist global flags.
#[tauri::command]
pub fn set_settings(
    app: AppHandle,
    settings: Settings,
    state: State<AppState>,
) -> Result<(), SettingsError> {
    let (cli, cfg_snapshot) = {
        let mut cfg = state.config.lock().unwrap();
        cfg.insider = settings.insider;
        cfg.update_disabled = settings.update_disabled;
        cfg.disable_gpu = settings.disable_gpu;
        cfg.frame = settings.frame;
        cfg.cli = settings.cli;
        cfg.vault_path = settings.vault_path;
        (cfg.cli, cfg.clone())
    };
    // sync_cli_daemon can block for up to ~2s tearing down the CLI daemon
    // (CliDaemon::drop's bounded thread-join) — must run with state.config
    // already unlocked, or every other command needing that lock (get_settings,
    // list_vaults, add_vault, open_vault, close_vault, ...) stalls for up to
    // 2s behind it. Mirrors set_cli_enabled below.
    sync_cli_daemon(&app, cli);
    save_global(&app, &cfg_snapshot)
}

/// Toggle just the CLI flag.
#[tauri::command]
pub fn set_cli_enabled(
    enabled: bool,
    state: State<AppState>,
    app: AppHandle,
) -> Result<(), SettingsError> {
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.cli = enabled;
        save_global(&app, &cfg)?;
    }
    sync_cli_daemon(&app, enabled);
    Ok(())
}

/// Return the URL prefix the frontend prepends to vault-relative media paths.
#[tauri::command]
pub fn get_resource_prefix(state: State<AppState>) -> Result<String, VaultError> {
    {
        let guard = state.vault_root.lock().unwrap();
        if guard.is_none() {
            return Err(VaultError::NoVault);
        }
    }
    let token = state.session_token.lock().unwrap().clone();
    Ok(format!("{VAULT_SCHEME}://{token}/"))
}

/// Return the active vault's merged config.
#[tauri::command]
pub fn get_vault_config(
    state: State<AppState>,
) -> Result<serde_json::Map<String, serde_json::Value>, VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(state.active_vault_config.lock().unwrap().clone())
}

/// Update one key in the active vault config in memory only.
#[tauri::command]
pub fn set_vault_config(
    key: String,
    value: serde_json::Value,
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    state.active_vault_config.lock().unwrap().insert(key, value);
    Ok(())
}

/// Flush the active vault config to disk.
#[tauri::command]
pub fn save_vault_config(state: State<AppState>) -> Result<(), VaultError> {
    flush_vault_config(&state)
}

/// Return the active vault's merged hotkey map.
#[tauri::command]
pub fn get_hotkeys(state: State<AppState>) -> Result<serde_json::Value, VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(hotkeys::to_value(&state.active_hotkeys.lock().unwrap()))
}

/// Replace the active in-memory hotkey map.
#[tauri::command]
pub fn set_hotkeys(
    map: serde_json::Map<String, serde_json::Value>,
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_hotkeys.lock().unwrap() = hotkeys::from_value(&map);
    Ok(())
}

/// Flush the active hotkey map.
#[tauri::command]
pub fn save_hotkeys(state: State<AppState>) -> Result<(), VaultError> {
    flush_hotkeys(&state)
}

/// Return the active vault's workspace split-tree.
#[tauri::command]
pub fn get_workspace(state: State<AppState>) -> Result<serde_json::Value, VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(workspace::to_value(&state.active_workspace.lock().unwrap()))
}

/// Replace the active in-memory workspace tree.
#[tauri::command]
pub fn set_workspace(tree: serde_json::Value, state: State<AppState>) -> Result<(), VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_workspace.lock().unwrap() = workspace::from_value(tree);
    Ok(())
}

/// Flush the active workspace tree.
#[tauri::command]
pub fn save_workspace(state: State<AppState>) -> Result<(), VaultError> {
    flush_workspace(&state)
}
