//! Settings > General > Launch on system startup. The OS login item is the
//! only record of the choice, so the toggle cannot drift from reality.

use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_autostart::ManagerExt;

use crate::VaultError;

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, VaultError> {
    app.autolaunch().is_enabled().map_err(fail)
}

/// Main window only: a pop-out has no business changing login items.
#[tauri::command]
pub fn set_autostart(
    enabled: bool,
    window: WebviewWindow,
    app: AppHandle,
) -> Result<(), VaultError> {
    if window.label() != "main" {
        return Err(VaultError::Io("only the main window can do this".into()));
    }
    let launcher = app.autolaunch();
    if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    }
    .map_err(fail)
}

fn fail(err: impl std::fmt::Display) -> VaultError {
    VaultError::Io(err.to_string())
}
