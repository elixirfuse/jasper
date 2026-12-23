//! The vault as the engine sees it in the running app. Reads go to disk
//! through the app's own contained readers. Writes go through the session's
//! mutation queue like every other change, but are not echo-suppressed: the
//! watcher then reindexes and refreshes open notes exactly as it does for a
//! file another program changed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tauri::AppHandle;

use super::io::{
    is_listed, scanned_stat, stat_of, walk_folder, IoError, LocalStat, VaultIo, CLOSED, MOVED,
};
use super::keys::{is_markdown, SyncFilter};
use crate::commands::helpers::{mutate_and_record, run_mutation, submit_mutation};
use crate::session::VaultSession;
use crate::VaultError;

pub struct SessionIo {
    session: Arc<VaultSession>,
    app: AppHandle,
    root: PathBuf,
    /// How this vault deletes files, as its settings say.
    delete_mode: String,
    /// Paths written through this IO, so the runner can tell its own writes
    /// from the user's.
    own: Arc<Mutex<Vec<(String, Instant)>>>,
    /// The session token when this IO was made. The window can switch to
    /// another vault while a cycle runs; its worker then belongs to that
    /// vault, so nothing more may go through it.
    token: String,
    /// Set when the sync thread that owns this IO is told to stop.
    stop: Option<Arc<AtomicBool>>,
}

impl SessionIo {
    /// `None` when no vault is open in the session any more.
    pub fn new(
        session: Arc<VaultSession>,
        app: AppHandle,
        own: Arc<Mutex<Vec<(String, Instant)>>>,
    ) -> Option<Self> {
        let (root, token) = (session.vault_root()?, session.session_token()?);
        let delete_mode = session
            .active_vault_config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get("delete_mode")
            .and_then(serde_json::Value::as_str)
            .filter(|mode| matches!(*mode, "permanent" | "trash" | "system"))
            .unwrap_or(crate::vault_config::DEFAULT_DELETE_MODE)
            .to_owned();
        Some(Self {
            session,
            app,
            root,
            delete_mode,
            own,
            token,
            stop: None,
        })
    }

    /// Close this IO as soon as `stop` is set. A cycle is not interrupted
    /// from outside; it ends at its next step in the vault, so a stopped
    /// thread writes nothing more and whoever waits for it waits less.
    pub fn until(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// The window still has the vault this IO was made for, and nobody
    /// stopped the sync it works for.
    fn open(&self) -> bool {
        !self
            .stop
            .as_ref()
            .is_some_and(|stop| stop.load(Ordering::SeqCst))
            && self.session.session_token().as_deref() == Some(self.token.as_str())
    }

    fn own(&self, rel: &str) {
        self.own
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((rel.to_owned(), Instant::now()));
    }

    /// A copy of a note in File Recovery before sync replaces or removes it.
    /// The remote keeps every version, but it is not at hand once a vault is
    /// disconnected or a disk is offline.
    fn keep(&self, rel: &str) {
        if !is_markdown(rel) || !self.open() {
            return;
        }
        if let Ok(current) = crate::fsio::read_file_at(&self.root, rel) {
            crate::commands::recovery::snapshot_hook(&self.app, &self.session, rel, &current, true);
        }
    }

    fn lookup(&self, rel: &str) -> Result<Option<LocalStat>, String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        match std::fs::symlink_metadata(self.root.join(rel)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
            Ok(_) => {}
        }
        // A symlink is followed only as far as the vault: the resolver refuses one that leaves it.
        let abs = crate::security::resolve_in_vault(&self.root, rel).map_err(|e| e.to_string())?;
        stat_of(&abs, rel)
    }
}

fn read_error(error: VaultError) -> IoError {
    match error {
        VaultError::NotFound => IoError::NotFound,
        VaultError::Io(message) if message.starts_with("file too large") => IoError::TooLarge,
        other => IoError::Io(other.to_string()),
    }
}

impl VaultIo for SessionIo {
    fn vault_label(&self) -> String {
        self.root
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Vault")
            .to_owned()
    }

    fn scan(&self, filter: &SyncFilter) -> Result<Vec<LocalStat>, String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        walk_folder(&self.root, filter)
    }

    fn stat(&self, rel: &str) -> Result<Option<LocalStat>, String> {
        self.lookup(rel)
    }

    fn listed(&self, rel: &str) -> Result<bool, String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        is_listed(&self.root, rel)
    }

    fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, IoError> {
        if !self.open() {
            return Err(IoError::Io(CLOSED.into()));
        }
        jasper_core::vault_io::read_capped(&self.root, rel, max, "sync").map_err(read_error)
    }

    fn write(
        &self,
        rel: &str,
        bytes: &[u8],
        mtime_ms: Option<u64>,
        expected: Option<&LocalStat>,
    ) -> Result<LocalStat, String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        self.keep(rel);
        let (root, written, bytes) = (self.root.clone(), rel.to_owned(), bytes.to_vec());
        let (op_root, expected) = (root.clone(), expected.cloned());
        // Compared and measured inside the job: the app's own saves are jobs
        // on the same worker, so none can land between the three steps and
        // be overwritten, or be recorded as the version written here.
        let res = submit_mutation(&self.session, move || {
            if scanned_stat(&op_root, &written).map_err(VaultError::Io)? != expected {
                return Ok(None);
            }
            // A new folder arrives with its first file.
            crate::security::ensure_parent_dirs(&op_root, &written)?;
            let abs = crate::security::resolve_in_vault(&op_root, &written)?;
            crate::fsio::atomic_write_bytes_with_mtime(&abs, &bytes, mtime_ms.map(u128::from))?;
            stat_of(&abs, &written).map_err(VaultError::Io)
        });
        // Precise refresh instead of a full invalidation: an overwrite of a
        // listed file keeps the list, a new file (not listed yet) drops it.
        // Runs on Err too: a watchdog timeout leaves the write in flight.
        self.session
            .file_index
            .apply_batch(&root, [("modified", rel)]);
        // `None`: not written, or removed by another program right after.
        let stat = res.map_err(|e| e.to_string())?.ok_or(MOVED)?;
        self.own(rel);
        Ok(stat)
    }

    fn delete(&self, rel: &str, expected: &LocalStat) -> Result<(), String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        self.keep(rel);
        let (root, rel, mode) = (self.root.clone(), rel.to_owned(), self.delete_mode.clone());
        let expected = expected.clone();
        // Compared inside the job, for the same reason as in `write`.
        let deleted = run_mutation(&self.session, move || {
            match scanned_stat(&root, &rel).map_err(VaultError::Io)? {
                // Already gone is the outcome that was wanted.
                None => Ok(true),
                Some(found) if found == expected => {
                    match crate::fsio::delete_at(&root, &rel, &mode) {
                        Err(VaultError::NotFound) => Ok(true),
                        other => other.map(|()| true),
                    }
                }
                Some(_) => Ok(false),
            }
        })
        .map_err(|e| e.to_string())?;
        if deleted {
            Ok(())
        } else {
            Err(MOVED.into())
        }
    }

    fn restore(&self, rel: &str, bytes: &[u8]) -> Result<LocalStat, String> {
        if !self.open() {
            return Err(CLOSED.into());
        }
        self.keep(rel);
        let (written, bytes) = (rel.to_owned(), bytes.to_vec());
        // A restore is one of the app's own saves: it suppresses its watcher
        // echo and reindexes the note like a save does.
        mutate_and_record(&self.session, rel, move |root| {
            crate::security::ensure_parent_dirs(root, &written)?;
            let abs = crate::security::resolve_in_vault(root, &written)?;
            crate::fsio::atomic_write_bytes_with_mtime(&abs, &bytes, None)
        })
        .map_err(|e| e.to_string())?;
        crate::commands::fs::reindex_after_write(&self.session, rel);
        self.own(rel);
        self.lookup(rel)?
            .ok_or_else(|| "vanished after write".to_owned())
    }

    fn preserve(&self, rel: &str, bytes: &[u8]) {
        if !self.open() {
            return;
        }
        if let Ok(text) = std::str::from_utf8(bytes) {
            crate::commands::recovery::snapshot_hook(&self.app, &self.session, rel, text, true);
        }
    }
}
