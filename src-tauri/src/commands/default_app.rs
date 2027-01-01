//! Settings > General > Default app. Neither command takes an argument: see
//! [`crate::default_app`] for why.

use super::helpers::blocking;
use crate::default_app::{self, DefaultAppStatus};
use crate::VaultError;

#[tauri::command]
pub async fn get_default_app_status() -> DefaultAppStatus {
    blocking(default_app::status).await
}

/// Returns the state as it is afterwards, which may be unchanged.
#[tauri::command]
pub async fn make_default_app() -> Result<DefaultAppStatus, VaultError> {
    blocking(default_app::make_default)
        .await
        .map_err(VaultError::Io)
}
