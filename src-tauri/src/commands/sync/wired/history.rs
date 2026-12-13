//! Version history: listing a file's versions across every device, reading
//! one, comparing it with the file on disk, and putting it back. The pieces
//! shared with [`super::setup`] are in [`super`].

use std::sync::{Arc, Mutex};

use tauri::AppHandle;

use crate::publish::diff::{compute_line_diff, DiffLine};
use crate::session::Session;
use crate::sync::cloud::history::{self, Cursor, HistoryPage, VersionRef};
use crate::sync::cloud::io::VaultIo;
use crate::sync::cloud::keys::is_syncable;
use crate::sync::cloud::remote::{self, RemoteCache};
use crate::sync::cloud::store::ObjectStore;
use crate::sync::cloud::vault_io::SessionIo;
use crate::VaultError;

use super::{load_settings, SyncError};

// ── history ───────────────────────────────────────────────────────────
//
// Every command here reads the remote, which for WebDAV is the network:
// `command(async)` keeps them off the main thread, where a slow server
// would freeze the window.

fn store(session: &Session) -> Result<Arc<dyn ObjectStore>, SyncError> {
    session.sync.store().ok_or(SyncError::NotConnected)
}

/// Every device the remote holds. Known from the last cycle; looked up
/// once when no cycle has run yet.
fn devices(session: &Session, store: &dyn ObjectStore) -> Result<Vec<String>, SyncError> {
    let mut devices = session.sync.devices();
    if devices.is_empty() {
        let dir = session.sync.dir().ok_or(SyncError::NotConnected)?;
        let me = load_settings(&dir)?
            .ok_or(SyncError::NotConnected)?
            .device_id;
        devices = remote::load(store, &mut RemoteCache::default(), &me)?
            .devices
            .into_keys()
            .collect();
    }
    Ok(devices)
}

fn text(bytes: Vec<u8>) -> Result<String, SyncError> {
    if bytes.len() as u64 > jasper_core::security::MAX_TEXT_FILE_SIZE {
        return Err(SyncError::NotText);
    }
    String::from_utf8(bytes).map_err(|_| SyncError::NotText)
}

/// Versions of a file from every device, newest first.
#[tauri::command(async)]
pub fn sync_history(
    state: Session,
    rel: String,
    before: Option<Cursor>,
    limit: Option<usize>,
) -> Result<HistoryPage, SyncError> {
    let store = store(&state)?;
    let devices = devices(&state, store.as_ref())?;
    history::list(
        &*store,
        &devices,
        &rel,
        before.as_ref(),
        limit.unwrap_or(50).clamp(1, 200),
    )
    .map_err(SyncError::from)
}

/// A version's text.
#[tauri::command(async)]
pub fn sync_read_version(state: Session, version: VersionRef) -> Result<String, SyncError> {
    let store = store(&state)?;
    text(history::read(&*store, &version)?)
}

/// What changed between a version and the file as it is now.
#[tauri::command(async)]
pub fn sync_diff(
    state: Session,
    rel: String,
    version: VersionRef,
) -> Result<Vec<DiffLine>, SyncError> {
    let store = store(&state)?;
    let old = text(history::read(&*store, &version)?)?;
    let new = match crate::fsio::read_file_at(&state.vault_root().ok_or(SyncError::NoVault)?, &rel)
    {
        Ok(current) => current,
        Err(VaultError::NotFound) => String::new(),
        Err(e) => return Err(SyncError::Io(e.to_string())),
    };
    Ok(compute_line_diff(&old, &new))
}

/// Put a version back as the file on disk. What is there now is kept in
/// File Recovery first, and the restored file syncs like any other save.
#[tauri::command(async)]
pub fn sync_restore(
    app: AppHandle,
    state: Session,
    rel: String,
    version: VersionRef,
) -> Result<(), SyncError> {
    let rel = may_sync(&rel)?;
    let store = store(&state)?;
    let bytes = history::read(&*store, &version)?;
    restore(app, state, &rel, bytes)
}

/// Bring back a deleted file: the last version before its deletion.
#[tauri::command(async)]
pub fn sync_restore_deleted(app: AppHandle, state: Session, rel: String) -> Result<(), SyncError> {
    let rel = may_sync(&rel)?;
    let store = store(&state)?;
    let devices = devices(&state, store.as_ref())?;
    let page = history::list(&*store, &devices, &rel, None, 20)?;
    // The deletion is the newest version; the one before it is the file.
    let version = page
        .versions
        .iter()
        .find(|version| !version.deleted)
        .ok_or(SyncError::Missing)?;
    let version = VersionRef {
        path: version.path.clone(),
        id: version.id.clone(),
        dev: version.dev.clone(),
    };
    let bytes = history::read(&*store, &version)?;
    restore(app, state, &rel, bytes)
}

/// Only paths that may sync: a version is never written into `.jasper/`.
fn may_sync(rel: &str) -> Result<String, SyncError> {
    is_syncable(rel)
        .then(|| rel.to_owned())
        .ok_or_else(|| SyncError::Invalid("not a path that can sync".into()))
}

fn restore(app: AppHandle, state: Session, rel: &str, bytes: Vec<u8>) -> Result<(), SyncError> {
    let io = SessionIo::new(state.0.clone(), app, Arc::new(Mutex::new(Vec::new())))
        .ok_or(SyncError::NoVault)?;
    io.restore(rel, &bytes).map(|_| ()).map_err(SyncError::Io)
}
