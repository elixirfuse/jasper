//! What the sync thread publishes: the snapshot commands read and the status
//! the vault's windows are sent. Written by the thread only.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use super::super::history::DeletedFile;
use super::super::state::{LogEntry, SyncSettings};
use super::super::store::ObjectStore;

/// A device the remote knows about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SyncDevice {
    pub id: String,
    /// Name its user chose for it.
    pub name: String,
    /// The vault folder it syncs, so a remote set up for another vault can be
    /// recognised before anything is written.
    pub label: String,
    pub app: String,
}

/// What the UI shows about sync, and what `vault://sync-status` carries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncStatus {
    /// `off` with no remote set up; else `syncing`, `paused`, `error` or `idle`.
    pub phase: &'static str,
    /// Why sync is paused, as a key the UI translates.
    pub pause_reason: Option<String>,
    pub last_sync_ms: u64,
    /// The last cycle's failure, shown until a cycle succeeds.
    pub last_error: Option<String>,
    pub device_name: String,
    /// This device's id, so the UI can tell it apart in `devices`.
    pub device_id: String,
    pub devices: Vec<SyncDevice>,
    pub log: Vec<LogEntry>,
    /// Files whose newest state on the remote is a deletion, newest first.
    pub deleted: Vec<DeletedFile>,
}

/// The thread's published snapshot. Written by the thread, read by commands.
#[derive(Default)]
pub(super) struct Shared {
    pub(super) settings: Mutex<Option<SyncSettings>>,
    pub(super) store: Mutex<Option<Arc<dyn ObjectStore>>>,
    pub(super) devices: Mutex<Vec<SyncDevice>>,
    pub(super) log: Mutex<Vec<LogEntry>>,
    pub(super) deleted: Mutex<Vec<DeletedFile>>,
    pub(super) last_sync_ms: AtomicU64,
    pub(super) last_error: Mutex<Option<String>>,
    pub(super) paused: AtomicBool,
    pub(super) busy: AtomicBool,
}

impl Shared {
    pub(super) fn status(&self) -> SyncStatus {
        let settings = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        let last_error = self
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let phase = match settings.as_ref() {
            Some(_) if self.paused.load(Ordering::SeqCst) => "paused",
            Some(_) if self.busy.load(Ordering::SeqCst) => "syncing",
            _ if last_error.is_some() => "error",
            Some(_) => "idle",
            None => "off",
        };
        SyncStatus {
            phase,
            pause_reason: settings.as_ref().and_then(|s| s.pause_reason.clone()),
            last_sync_ms: self.last_sync_ms.load(Ordering::SeqCst),
            last_error,
            device_name: settings
                .as_ref()
                .map_or_else(String::new, |s| s.device_name.clone()),
            device_id: settings
                .as_ref()
                .map_or_else(String::new, |s| s.device_id.clone()),
            devices: self
                .devices
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            log: self.log.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            deleted: self
                .deleted
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
        }
    }
}
