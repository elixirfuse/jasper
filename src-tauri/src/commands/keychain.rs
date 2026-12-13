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

/// Names only Rust writes. `sync.<vault id>.password` is stored by
/// `sync_connect` after its native OK/Cancel dialog; through this generic
/// setter, any script in the window (plugins included) could replace it with
/// no dialog. Deleting stays allowed so Settings > Keychain can remove it.
fn reserved_for_rust(name: &str) -> bool {
    name.starts_with("sync.")
}

/// Store (or overwrite) a secret in the OS credential store.
#[tauri::command]
pub async fn keychain_set(
    app: AppHandle,
    name: String,
    value: String,
) -> Result<(), KeychainError> {
    if reserved_for_rust(&name) {
        return Err(KeychainError::InvalidName(
            "this name is managed by Jasper; set it from its own settings".into(),
        ));
    }
    crate::commands::helpers::blocking(move || {
        keychain::set(&backend(&app), &index_path(&app)?, &name, &value)
    })
    .await
}

/// Remove a secret from the OS credential store and the name index.
#[tauri::command]
pub async fn keychain_delete(app: AppHandle, name: String) -> Result<(), KeychainError> {
    crate::commands::helpers::blocking(move || {
        keychain::delete(&backend(&app), &index_path(&app)?, &name)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::reserved_for_rust;

    #[test]
    fn sync_passwords_are_reserved_but_import_tokens_are_not() {
        assert!(reserved_for_rust("sync.0f3a.password"));
        // The import modal stores its API token through keychain_set.
        assert!(!reserved_for_rust("import.notion.token"));
        assert!(!reserved_for_rust("openai-key"));
    }
}
