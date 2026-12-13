//! Tauri commands for cloud sync and version history (`crate::sync::cloud`).
//!
//! [`sync_capabilities`] is compiled in every build, so the UI can hide
//! itself when the feature is absent. The rest exist only with `sync`.
//!
//! Security:
//! - A remote's password is written to the OS credential store and read
//!   there by the sync thread. No command returns it; the config reports only
//!   whether one is stored.
//! - Connecting a vault to a remote starts an ongoing upload of its files.
//!   Plugins share the webview's IPC and can call `sync_connect`, so the
//!   decision is confirmed in a native dialog, like an API import.
//! - Versions are only ever restored to paths that may sync: never into
//!   `.jasper/`.

use serde::Serialize;

/// Whether this build has sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SyncCapabilities {
    pub available: bool,
}

#[tauri::command]
pub fn sync_capabilities() -> SyncCapabilities {
    SyncCapabilities {
        available: cfg!(feature = "sync"),
    }
}

/// Start the sync thread for the vault just opened in this window. Called
/// after the identity is published, from every path that opens a vault.
pub(crate) fn start(session: &crate::session::Session, app: &tauri::AppHandle) {
    #[cfg(feature = "sync")]
    {
        let Some(vault_id) = session.active_vault_id() else {
            return;
        };
        let for_secret = app.clone();
        let secret: Secret = Arc::new(move || read_password(&for_secret, &vault_id));
        session.sync.start(&session.0, app, secret);
    }
    #[cfg(not(feature = "sync"))]
    let _ = (session, app);
}

/// A vault was removed from the registry: its sync settings, state and clone
/// go with it. The remote is not touched.
pub(crate) fn forget(app: &tauri::AppHandle, vault_id: &str) {
    #[cfg(feature = "sync")]
    {
        use tauri::Manager;

        if !crate::recovery::valid_vault_id(vault_id) {
            return;
        }
        let open_in = app
            .try_state::<crate::AppState>()
            .and_then(|state| state.session_for_vault(vault_id));
        let (app, vault_id, wait) = (app.clone(), vault_id.to_owned(), open_in.is_some());
        let remove = move || {
            // Its sync thread saves the state as it leaves: it has to be
            // gone, or the folder comes back with that state in it.
            if let Some(session) = &open_in {
                session.sync.stop_and_wait();
            }
            if let Ok(dir) = app.path().app_config_dir() {
                let _ = std::fs::remove_dir_all(dir.join("sync").join(&vault_id));
            }
            wired::forget_password(&app, &vault_id);
        };
        // Waiting for a thread is not for the caller, which is a command on
        // the main thread. A vault open nowhere has none to wait for.
        if wait {
            std::thread::spawn(remove);
        } else {
            remove();
        }
    }
    #[cfg(not(feature = "sync"))]
    let _ = (app, vault_id);
}

#[cfg(feature = "sync")]
use crate::sync::cloud::runner::Secret;

#[cfg(feature = "sync")]
pub use wired::*;

#[cfg(feature = "sync")]
mod wired {
    use std::path::{Path, PathBuf};

    use serde::{Deserialize, Serialize};
    use tauri::AppHandle;

    use crate::keychain;
    use crate::session::Session;
    use crate::sync::cloud::history::{DeletedFile, HistoryError};
    use crate::sync::cloud::keys::SyncFilter;
    use crate::sync::cloud::merge::ConflictPolicy;
    use crate::sync::cloud::remote::LoadError;
    use crate::sync::cloud::runner::{sync_dir, SyncDevice};
    use crate::sync::cloud::state::{self, RemoteConfig, StateError, SyncSettings};
    use crate::sync::cloud::store::StoreError;
    /// Error codes for the frontend: `{ code, message }`.
    #[derive(Debug, thiserror::Error, Serialize, PartialEq, Eq)]
    #[serde(tag = "code", content = "message")]
    pub enum SyncError {
        #[error("no vault is open")]
        NoVault,
        #[error("sync is not set up for this vault")]
        NotConnected,
        #[error("{0}")]
        Invalid(String),
        #[error("{0}")]
        Remote(String),
        #[error("the remote rejected the credentials; reconnect with the right password")]
        Unauthorized,
        #[error("the credential store failed: {0}")]
        Keychain(String),
        #[error("io error: {0}")]
        Io(String),
        #[error("that version is no longer on the remote")]
        Missing,
        #[error("that version is not a text file")]
        NotText,
        #[error("cancelled")]
        Cancelled,
    }

    impl From<StoreError> for SyncError {
        fn from(error: StoreError) -> Self {
            match error {
                StoreError::Unauthorized => SyncError::Unauthorized,
                other => SyncError::Remote(other.to_string()),
            }
        }
    }

    impl From<StateError> for SyncError {
        fn from(error: StateError) -> Self {
            SyncError::Invalid(error.to_string())
        }
    }

    impl From<HistoryError> for SyncError {
        fn from(error: HistoryError) -> Self {
            match error {
                HistoryError::Store(error) => error.into(),
                HistoryError::Invalid => SyncError::Invalid("not a valid version".into()),
                HistoryError::Missing => SyncError::Missing,
                HistoryError::Corrupt => {
                    SyncError::Remote("the version on the remote is unreadable".into())
                }
            }
        }
    }

    impl From<LoadError> for SyncError {
        fn from(error: LoadError) -> Self {
            match error {
                LoadError::Store(error) => error.into(),
                LoadError::Corrupt(message) => SyncError::Invalid(format!(
                    "the remote holds something Jasper cannot read: {message}"
                )),
            }
        }
    }

    /// Sync settings as the UI reads and edits them. No secrets.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct SyncConfig {
        pub remote: RemoteConfig,
        pub device_name: String,
        pub conflict: ConflictPolicy,
        pub filter: SyncFilter,
        pub max_file_mb: u64,
        pub history_days: u64,
        pub poll_secs: u64,
        /// A password is stored for this remote.
        #[serde(default)]
        pub has_password: bool,
    }

    impl SyncConfig {
        fn of(settings: &SyncSettings, has_password: bool) -> Self {
            Self {
                remote: settings.remote.clone(),
                device_name: settings.device_name.clone(),
                conflict: settings.conflict,
                filter: settings.filter.clone(),
                max_file_mb: settings.max_file_mb,
                history_days: settings.history_days,
                poll_secs: settings.poll_secs,
                has_password,
            }
        }

        /// Everything but the remote, onto existing settings.
        fn apply_to(self, settings: &mut SyncSettings) -> Result<(), SyncError> {
            if self.remote != settings.remote {
                return Err(SyncError::Invalid(
                    "the remote can only be changed by connecting again".into(),
                ));
            }
            settings.device_name = self.device_name;
            settings.conflict = self.conflict;
            settings.filter = self.filter;
            settings.max_file_mb = self.max_file_mb;
            settings.history_days = self.history_days;
            settings.poll_secs = self.poll_secs;
            settings.normalize()?;
            Ok(())
        }
    }

    /// What connecting to a remote would join, read from it before anything
    /// is written.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub struct SyncPreview {
        /// Devices already syncing there. This device is left out.
        pub devices: Vec<SyncDevice>,
        /// Files the remote holds that are not deleted.
        pub files: usize,
        /// Those devices sync a vault with another name than this one's.
        pub other_vault: bool,
        /// The vault sits in a folder another program syncs (Dropbox, iCloud
        /// Drive, OneDrive), which would race this sync.
        pub cloud_folder: bool,
    }

    /// Deleted files, newest first, as the last cycle saw them.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize)]
    pub struct DeletedPage {
        pub files: Vec<DeletedFile>,
    }

    // ── where things live ────────────────────────────────────────────────

    pub(super) fn vault_id(session: &Session) -> Result<String, SyncError> {
        session.active_vault_id().ok_or(SyncError::NoVault)
    }

    pub(super) fn dir(app: &AppHandle, session: &Session) -> Result<PathBuf, SyncError> {
        sync_dir(app, session).ok_or(SyncError::NoVault)
    }

    pub(super) fn vault_name(session: &Session) -> String {
        session
            .vault_root()
            .and_then(|root| {
                root.file_name()
                    .and_then(|name| name.to_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "Vault".to_owned())
    }

    pub(super) fn load_settings(dir: &Path) -> Result<Option<SyncSettings>, SyncError> {
        state::load_config(dir).map_err(SyncError::from)
    }

    fn password_name(vault_id: &str) -> String {
        format!("sync.{vault_id}.password")
    }

    /// Whether a password is stored. Read from the names index, so the value
    /// itself is never fetched just to answer it.
    pub(super) fn has_password(app: &AppHandle, vault_id: &str) -> Result<bool, SyncError> {
        Ok(keychain::read_index(&keychain_index(app)?).contains(&password_name(vault_id)))
    }

    fn keychain_index(app: &AppHandle) -> Result<PathBuf, SyncError> {
        crate::commands::keychain::index_path(app).map_err(|e| SyncError::Keychain(e.to_string()))
    }

    pub(super) fn save_password(
        app: &AppHandle,
        vault_id: &str,
        password: &str,
    ) -> Result<(), SyncError> {
        keychain::set(
            &crate::commands::keychain::backend(app),
            &keychain_index(app)?,
            &password_name(vault_id),
            password,
        )
        .map_err(|e| SyncError::Keychain(e.to_string()))
    }

    pub(super) fn forget_password(app: &AppHandle, vault_id: &str) {
        if let Ok(index) = keychain_index(app) {
            let _ = keychain::delete(
                &crate::commands::keychain::backend(app),
                &index,
                &password_name(vault_id),
            );
        }
    }

    // ── the commands ────────────────────────────────────────────────────

    mod history;
    mod preview;
    mod setup;

    pub use history::*;
    pub use setup::*;
}

/// Read the remote's password from the OS credential store. Rust-side only.
#[cfg(feature = "sync")]
fn read_password(app: &tauri::AppHandle, vault_id: &str) -> Result<Option<String>, String> {
    use tauri::Manager;

    let name = format!("sync.{vault_id}.password");
    let index = app
        .path()
        .app_config_dir()
        .map(|dir| dir.join("keychain.json"))
        .map_err(|e| e.to_string())?;
    // The index says whether there is one, so a missing password is not an error from the store.
    if !crate::keychain::read_index(&index).contains(&name) {
        return Ok(None);
    }
    crate::commands::keychain::backend(app)
        .get(&name)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "sync")]
use std::sync::Arc;
