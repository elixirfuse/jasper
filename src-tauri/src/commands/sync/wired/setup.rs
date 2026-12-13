//! Setting a vault up to sync, and running it: the remote, the settings,
//! pause and resume, the log and the deleted files. The pieces shared with
//! [`super::history`] are in [`super`]; looking at a remote before
//! connecting is [`super::preview`].
//!
//! The sync thread owns the settings and the state while it runs, and saves
//! the state as it leaves. A command that deletes or replaces either waits
//! for the thread to be gone first (`stop_and_wait`), and is `async` so that
//! wait is never the main thread's.

use std::path::Path;

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::session::Session;
use crate::sync::cloud::runner::SyncStatus;
use crate::sync::cloud::state::{self, RemoteConfig, SyncSettings, GUARDS};

use super::preview::{connect_message, prepare, probe};
use super::{
    dir, forget_password, has_password, load_settings, save_password, vault_id, vault_name,
    DeletedPage, SyncConfig, SyncError, SyncPreview,
};

/// [`SyncSlots::stop_and_wait`] off the async runtime: the join can take one
/// git network timeout (120 s), and a runtime worker parked that long
/// starves every other async command. A panic inside it is re-raised here,
/// exactly as when it ran inline.
///
/// [`SyncSlots::stop_and_wait`]: crate::sync::cloud::runner::SyncSlots::stop_and_wait
async fn stop_and_wait(state: &Session) {
    let session = state.clone();
    if let Err(e) = tokio::task::spawn_blocking(move || session.sync.stop_and_wait()).await {
        if e.is_panic() {
            std::panic::resume_unwind(e.into_panic());
        }
    }
}

// ── commands ──────────────────────────────────────────────────────────

#[tauri::command]
pub fn sync_status(state: Session) -> SyncStatus {
    state.sync.status()
}

#[tauri::command]
pub fn sync_config(app: AppHandle, state: Session) -> Result<Option<SyncConfig>, SyncError> {
    let id = vault_id(&state)?;
    let dir = dir(&app, &state)?;
    let Some(settings) = load_settings(&dir)? else {
        return Ok(None);
    };
    let has_password = match settings.remote {
        RemoteConfig::WebDav { .. } => has_password(&app, &id)?,
        RemoteConfig::Git { .. } => false,
    };
    Ok(Some(SyncConfig::of(&settings, has_password)))
}

/// Report what connecting to `remote` would join.
#[tauri::command]
pub async fn sync_preview(
    app: AppHandle,
    state: Session,
    remote: RemoteConfig,
    username: String,
    password: String,
) -> Result<SyncPreview, SyncError> {
    let id = vault_id(&state)?;
    let (dir, vault) = (dir(&app, &state)?, vault_name(&state));
    let (remote, username, password) = prepare(&app, &id, &dir, remote, username, password)?;
    let root = state.vault_root().ok_or(SyncError::NoVault)?;
    probe(&dir, &remote, &username, &password, &vault, &root)
}

/// Connect this vault to a remote, once a native dialog confirms it.
#[tauri::command]
pub async fn sync_connect(
    app: AppHandle,
    state: Session,
    remote: RemoteConfig,
    username: String,
    password: String,
) -> Result<SyncStatus, SyncError> {
    let id = vault_id(&state)?;
    let (dir, vault) = (dir(&app, &state)?, vault_name(&state));
    let (remote, username, password) = prepare(&app, &id, &dir, remote, username, password)?;
    let root = state.vault_root().ok_or(SyncError::NoVault)?;
    let preview = probe(&dir, &remote, &username, &password, &vault, &root)?;

    let mut dialog = app
        .dialog()
        .message(connect_message(&remote, &preview, &vault))
        .title("Sync this vault?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancel);
    if let Some(window) = app.get_webview_window(&state.label) {
        dialog = dialog.parent(&window);
    }
    // Blocking is fine: async commands run off the main thread.
    if !dialog.blocking_show() {
        return Err(SyncError::Cancelled);
    }

    stop_and_wait(&state).await;
    let connected = connect(&app, &id, &dir, &remote, username, &password);
    // Sync runs again whatever happened: with the new remote when it was
    // saved, with the one before it when not.
    super::super::start(&state, &app);
    connected?;
    Ok(state.sync.status())
}

/// Store the remote and its password. The sync thread is not running.
fn connect(
    app: &AppHandle,
    id: &str,
    dir: &Path,
    remote: &RemoteConfig,
    username: String,
    password: &str,
) -> Result<(), SyncError> {
    let previous = load_settings(dir)?;
    // Another remote is another history: nothing of the old one applies.
    let same_remote = previous
        .as_ref()
        .is_some_and(|settings| settings.remote == *remote);
    let mut settings = match previous.as_ref().filter(|_| same_remote) {
        Some(settings) => settings.clone(),
        _ => SyncSettings::new(remote.clone())?,
    };
    settings.remote = match remote {
        RemoteConfig::WebDav { url, .. } => RemoteConfig::WebDav {
            url: url.clone(),
            username,
        },
        RemoteConfig::Git { .. } => remote.clone(),
    };
    settings.normalize()?;
    match settings.remote {
        RemoteConfig::WebDav { .. } => {
            if !password.is_empty() {
                save_password(app, id, password)?;
            } else if !stored_password_applies(same_remote, || has_password(app, id))? {
                return Err(SyncError::Invalid(
                    "enter the password, or reconnect to change the remote".into(),
                ));
            }
        }
        RemoteConfig::Git { .. } => {
            // The password kept for a remote that was there before.
            forget_password(app, id);
        }
    }
    // Last, once nothing above can refuse: the old remote keeps its state
    // when the new one is turned down. Before the settings are saved, so
    // the new remote is never read against the old one's state.
    if !same_remote {
        let _ = std::fs::remove_file(state::state_path(dir));
        let _ = std::fs::remove_dir_all(dir.join("repo"));
    }
    state::save_config(dir, &settings)?;
    Ok(())
}

/// Whether connecting with no password typed may keep the stored one. Only
/// for the remote it was typed for: a WebDAV password stored for share A was
/// otherwise kept when the vault moved to share B, and the first cycle sent
/// it to B as Basic auth.
fn stored_password_applies(
    same_remote: bool,
    has_stored: impl FnOnce() -> Result<bool, SyncError>,
) -> Result<bool, SyncError> {
    Ok(same_remote && has_stored()?)
}

/// Forget the remote. Nothing is removed from it: other devices keep
/// their files and the whole history.
#[tauri::command]
pub async fn sync_disconnect(app: AppHandle, state: Session) -> Result<(), SyncError> {
    let id = vault_id(&state)?;
    let dir = dir(&app, &state)?;
    stop_and_wait(&state).await;
    for name in [state::CONFIG_FILE, state::STATE_FILE] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    for folder in ["repo", "probe"] {
        let _ = std::fs::remove_dir_all(dir.join(folder));
    }
    forget_password(&app, &id);
    Ok(())
}

#[tauri::command]
pub async fn sync_set_config(
    app: AppHandle,
    state: Session,
    config: SyncConfig,
) -> Result<SyncConfig, SyncError> {
    let id = vault_id(&state)?;
    let dir = dir(&app, &state)?;
    // The thread saves its own copy of the settings when a guard pauses it.
    stop_and_wait(&state).await;
    let saved = load_settings(&dir).and_then(|settings| {
        let mut settings = settings.ok_or(SyncError::NotConnected)?;
        config.apply_to(&mut settings)?;
        state::save_config(&dir, &settings)?;
        Ok(settings)
    });
    super::super::start(&state, &app);
    let settings = saved?;
    let has_password = match settings.remote {
        RemoteConfig::WebDav { .. } => has_password(&app, &id)?,
        RemoteConfig::Git { .. } => false,
    };
    Ok(SyncConfig::of(&settings, has_password))
}

/// Start over from the files on disk and what the remote holds: the
/// state is rebuilt on the next cycle. For a state file that is corrupt.
#[tauri::command]
pub async fn sync_reset_state(app: AppHandle, state: Session) -> Result<SyncStatus, SyncError> {
    let dir = dir(&app, &state)?;
    if load_settings(&dir)?.is_none() {
        return Err(SyncError::NotConnected);
    }
    // Or the thread saves the state again right after it was set aside.
    stop_and_wait(&state).await;
    let stamp = crate::commands::helpers::now_ms();
    let aside = dir.join(format!("state-unreadable-{stamp}.json"));
    let _ = std::fs::rename(state::state_path(&dir), aside);
    super::super::start(&state, &app);
    Ok(state.sync.status())
}

#[tauri::command]
pub fn sync_pause(app: AppHandle, state: Session, paused: bool) -> Result<SyncStatus, SyncError> {
    let dir = dir(&app, &state)?;
    let mut settings = load_settings(&dir)?.ok_or(SyncError::NotConnected)?;
    settings.paused = paused;
    if !paused {
        settings.pause_reason = None;
    }
    state::save_config(&dir, &settings)?;
    state.sync.pause(paused);
    Ok(state.sync.status())
}

/// Resume. With `approve`, the named safety guard counts as approved for
/// the next ten minutes, so a resume that means it gets through.
#[tauri::command]
pub fn sync_resume(
    app: AppHandle,
    state: Session,
    approve: Option<String>,
) -> Result<SyncStatus, SyncError> {
    match approve.as_deref().filter(|guard| !guard.is_empty()) {
        None => sync_pause(app, state, false),
        Some(guard) if GUARDS.contains(&guard) => {
            state.sync.approve(guard);
            Ok(state.sync.status())
        }
        Some(_) => Err(SyncError::Invalid("unknown guard".into())),
    }
}

/// Look at the vault and the remote now, whatever the timers say.
#[tauri::command]
pub fn sync_now(state: Session) -> Result<SyncStatus, SyncError> {
    if state.sync.dir().is_none() {
        return Err(SyncError::NotConnected);
    }
    state.sync.now();
    Ok(state.sync.status())
}

/// Deleted files as the last cycle saw them: newest first, bounded.
#[tauri::command]
pub fn sync_deleted(state: Session) -> Result<DeletedPage, SyncError> {
    if state.sync.dir().is_none() {
        return Err(SyncError::NotConnected);
    }
    Ok(DeletedPage {
        files: state.sync.status().deleted,
    })
}

#[cfg(test)]
mod tests {
    use super::stored_password_applies;

    #[test]
    fn a_stored_password_is_kept_only_for_the_same_remote() {
        assert!(stored_password_applies(true, || Ok(true)).unwrap());
        assert!(!stored_password_applies(true, || Ok(false)).unwrap());
        // Another remote: the password stored for the old one never applies,
        // and the keychain is not even asked.
        assert!(!stored_password_applies(false, || panic!("keychain read")).unwrap());
    }
}
