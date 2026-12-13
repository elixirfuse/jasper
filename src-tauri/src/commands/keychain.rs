//! Tauri commands for Settings > Keychain. Thin wrappers over
//! [`crate::keychain`]; see that module for the security model (values are
//! write-only from the webview: there is intentionally no get command).

use crate::keychain::{self, KeychainError, OsBackend};
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

pub(crate) fn index_path(app: &AppHandle) -> Result<PathBuf, KeychainError> {
    app.path()
        .app_config_dir()
        .map(|d| d.join("keychain.json"))
        .map_err(|e| KeychainError::Io(e.to_string()))
}

pub(crate) fn backend(app: &AppHandle) -> OsBackend {
    OsBackend {
        service: app.config().identifier.clone(),
    }
}

/// Names of stored secrets (sorted). Never returns values.
#[tauri::command]
pub fn keychain_list(app: AppHandle) -> Result<Vec<String>, KeychainError> {
    Ok(keychain::list(&index_path(&app)?))
}

/// Store (or overwrite) a secret in the OS credential store.
#[tauri::command]
pub fn keychain_set(app: AppHandle, name: String, value: String) -> Result<(), KeychainError> {
    keychain::set(&backend(&app), &index_path(&app)?, &name, &value)
}

/// Remove a secret from the OS credential store and the name index.
#[tauri::command]
pub fn keychain_delete(app: AppHandle, name: String) -> Result<(), KeychainError> {
    keychain::delete(&backend(&app), &index_path(&app)?, &name)
}
