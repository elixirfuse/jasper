//! Vault files may request features. Only this device can allow them.
use std::path::PathBuf;

use jasper_core::security::single_line_display;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::session::{OwnerSession, Session, VaultSession};
use crate::{GlobalConfig, VaultError};

const RESTRICTED: &str = "Restricted mode is on for this vault";

impl GlobalConfig {
    pub(crate) fn restricted(&self, id: &str) -> bool {
        !self.unrestricted_vaults.contains(id)
    }

    /// Overwrite can reuse a registry id. Keep denials but never let the
    /// replacement folder inherit the old folder's grants.
    pub(crate) fn reset_vault_approvals(&mut self, id: &str) {
        self.unrestricted_vaults.remove(id);
        self.approved_plugins.remove(id);
        self.trusted_plugin_hashes.remove(id);
        self.trusted_plugin_permissions.remove(id);
        self.trusted_snippets.remove(id);
        self.trusted_themes.remove(id);
        self.trusted_core_plugins.remove(id);
        if let Some(saved) = self.plugin_permissions.get_mut(id) {
            saved.connect.clear();
            saved.exec.clear();
        }
    }
}

// Capture root and id together. A new canonical target at the old registry
// path must not inherit the original folder's permissions.
fn current(state: &VaultSession) -> Result<(PathBuf, String), VaultError> {
    let (root, id) = state.root_and_id().ok_or(VaultError::NoVault)?;
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let entry = cfg.vaults.get(&id).ok_or(VaultError::NoVault)?;
    if root != std::path::Path::new(&entry.path) {
        return Err(VaultError::OutsideVault);
    }
    Ok((root, id))
}

pub(super) fn unrestricted(state: &VaultSession) -> Result<(PathBuf, String), VaultError> {
    let (root, id) = current(state)?;
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    if cfg.restricted(&id) {
        return Err(VaultError::InvalidPath(RESTRICTED.into()));
    }
    Ok((root, id))
}

/// A disk read may finish after a revocation, a mode change or a vault switch.
pub(super) fn check_approval(
    state: &VaultSession,
    snapshot: &GlobalConfig,
    id: &str,
    plugin: &str,
) -> Result<(), VaultError> {
    use super::plugin_pin::PluginPin;
    let (_, active) = unrestricted(state)?;
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let pin = PluginPin::stored(&cfg, id, plugin);
    if active != id || pin.is_none() || pin != PluginPin::stored(snapshot, id, plugin) {
        return Err(VaultError::InvalidPath("plugin approval changed".into()));
    }
    Ok(())
}

#[tauri::command]
pub fn get_restricted_mode(state: Session) -> bool {
    unrestricted(&state).is_err()
}

// Reject stale decisions even if a window closed and reopened the same folder.
fn change_mode(
    state: &VaultSession,
    token: &str,
    restricted: bool,
    persist: impl FnOnce() -> Result<(), crate::SettingsError>,
) -> Result<(), VaultError> {
    let (_, id) = current(state)?;
    if state.session_token().as_deref() != Some(token) {
        return Err(VaultError::NoVault);
    }
    {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.restricted(&id) == restricted {
            return Ok(());
        }
        if restricted {
            cfg.unrestricted_vaults.remove(&id);
        } else {
            cfg.unrestricted_vaults.insert(id.clone());
        }
    }
    if let Err(err) = persist() {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if restricted {
            cfg.unrestricted_vaults.insert(id);
        } else {
            cfg.unrestricted_vaults.remove(&id);
        }
        return Err(VaultError::Io(err.to_string()));
    }
    if restricted {
        state.reset_plugin_runtime();
    }
    Ok(())
}

/// The requested id only guards against a stale Settings panel. The session
/// supplies the root, the id to change and the name in the native question.
#[tauri::command]
pub async fn set_restricted_mode(
    app: AppHandle,
    state: OwnerSession,
    vault_id: String,
    restricted: bool,
) -> Result<bool, VaultError> {
    static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _guard = CHANGING
        .try_lock()
        .map_err(|_| VaultError::Io("another mode change is pending".into()))?;
    let token = state.session_token().ok_or(VaultError::NoVault)?;
    let (root, id) = current(&state)?;
    if id != vault_id {
        return Err(VaultError::NoVault);
    }
    if !restricted {
        let window = app
            .get_webview_window(&state.label)
            .ok_or(VaultError::NoVault)?;
        let path = single_line_display(&root.to_string_lossy());
        let question = app.dialog()
            .message(format!("Only continue if you trust this folder and everyone who can change it. Previously approved plugins and custom CSS can run again. Each new plugin still needs your approval.\n\n{path}"))
            .title("Turn off Restricted Mode for this vault?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancelCustom("Turn off Restricted Mode".into(), "Cancel".into()))
            .parent(&window);
        if !super::helpers::blocking(move || question.blocking_show()).await {
            return Ok(false);
        }
    }
    // Never wait for a native dialog under the lifecycle gate.
    super::registry::helpers::lifecycle(&app, move |app, _| {
        change_mode(&state, &token, restricted, || {
            crate::config::persist(app, &state.config)
        })?;
        Ok(true)
    })
    .await
}

#[cfg(test)]
#[path = "restricted_tests.rs"]
mod tests;
