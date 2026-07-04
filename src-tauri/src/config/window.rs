use super::io::{app_config_dir, atomic_write_json};
use super::types::{SettingsError, WindowState};
use std::path::{Path, PathBuf};

/// `<app_config_dir>/<vaultId>.json`.
pub fn window_state_path(dir: &Path, vault_id: &str) -> PathBuf {
    dir.join(format!("{vault_id}.json"))
}

/// Read a vault's saved window state. `Ok(None)` if the file is absent.
pub fn load_window_state(
    app: &tauri::AppHandle,
    vault_id: &str,
) -> Result<Option<WindowState>, SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    if !path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&path)?;
    let ws: WindowState = serde_json::from_str(&raw)?;
    Ok(Some(ws))
}

/// Persist a vault's window state atomically.
pub fn save_window_state(
    app: &tauri::AppHandle,
    vault_id: &str,
    state: &WindowState,
) -> Result<(), SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    let json = serde_json::to_string_pretty(state)?;
    atomic_write_json(&path, &json)
}

/// Delete a vault's window-state file (called when a vault is removed from the
/// registry). Missing file is a no-op.
pub fn delete_window_state(app: &tauri::AppHandle, vault_id: &str) -> Result<(), SettingsError> {
    let path = window_state_path(&app_config_dir(app)?, vault_id);
    if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}
