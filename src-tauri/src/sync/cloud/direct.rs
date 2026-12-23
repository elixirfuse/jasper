//! A [`VaultIo`] over a plain folder. Test-only: the real vault goes through
//! the app's mutation queue and File Recovery, which need a Tauri app.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use crate::sync::cloud::io::{
    is_listed, scanned_stat, stat_of, walk_folder, IoError, LocalStat, VaultIo, MOVED,
};
use crate::sync::cloud::keys::SyncFilter;
use crate::sync::cloud::mem::Hook;

#[derive(Default)]
struct Journal {
    preserved: Vec<(String, Vec<u8>)>,
}

#[derive(Default)]
pub struct DirectIo {
    pub root: PathBuf,
    pub label: String,
    /// Runs right after the n-th read from now (1 is the next one): a save
    /// that lands while the cycle works on the bytes it just read.
    pub after_read: Mutex<Option<(u32, Hook)>>,
    journal: Mutex<Journal>,
}

impl DirectIo {
    pub fn new(root: &Path, label: &str) -> Self {
        Self {
            root: root.to_path_buf(),
            label: label.to_owned(),
            after_read: Mutex::default(),
            journal: Mutex::default(),
        }
    }

    pub fn preserved(&self) -> Vec<(String, Vec<u8>)> {
        self.journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .preserved
            .clone()
    }

    fn resolve(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    /// Write whatever is there now: how a test puts a file in place.
    pub fn put(&self, rel: &str, bytes: &[u8], mtime_ms: Option<u64>) -> Result<LocalStat, String> {
        let abs = self.resolve(rel);
        if let Some(parent) = abs.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = abs.with_extension(format!("tmp-{nanos}"));
        std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
        if let Err(e) = std::fs::rename(&tmp, &abs) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        if let Some(ms) = mtime_ms {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&abs)
                .map_err(|e| e.to_string())?;
            file.set_modified(UNIX_EPOCH + Duration::from_millis(ms))
                .map_err(|e| e.to_string())?;
        }
        stat_of(&abs, rel)?.ok_or_else(|| "vanished after write".to_owned())
    }
}

impl VaultIo for DirectIo {
    fn vault_label(&self) -> String {
        self.label.clone()
    }

    fn scan(&self, filter: &SyncFilter) -> Result<Vec<LocalStat>, String> {
        walk_folder(&self.root, filter)
    }

    fn stat(&self, rel: &str) -> Result<Option<LocalStat>, String> {
        stat_of(&self.resolve(rel), rel)
    }

    fn listed(&self, rel: &str) -> Result<bool, String> {
        is_listed(&self.root, rel)
    }

    fn read(&self, rel: &str, max: u64) -> Result<Vec<u8>, IoError> {
        use std::io::Read;
        let abs = self.resolve(rel);
        let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => IoError::NotFound,
            _ => IoError::Io(e.to_string()),
        })?;
        if !meta.is_file() {
            return Err(IoError::Io("not a regular file".into()));
        }
        let mut buf = Vec::new();
        std::fs::File::open(&abs)
            .map_err(|e| IoError::Io(e.to_string()))?
            .take(max.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| IoError::Io(e.to_string()))?;
        if buf.len() as u64 > max {
            return Err(IoError::TooLarge);
        }
        let mut hook = self.after_read.lock().unwrap();
        match hook.take() {
            Some((1, run)) => run(),
            Some((left, run)) => *hook = Some((left - 1, run)),
            None => {}
        }
        Ok(buf)
    }

    fn write(
        &self,
        rel: &str,
        bytes: &[u8],
        mtime_ms: Option<u64>,
        expected: Option<&LocalStat>,
    ) -> Result<LocalStat, String> {
        if scanned_stat(&self.root, rel)?.as_ref() != expected {
            return Err(MOVED.into());
        }
        self.put(rel, bytes, mtime_ms)
    }

    fn delete(&self, rel: &str, expected: &LocalStat) -> Result<(), String> {
        match scanned_stat(&self.root, rel)? {
            // Already gone is the outcome that was wanted.
            None => Ok(()),
            Some(found) if found == *expected => {
                std::fs::remove_file(self.resolve(rel)).map_err(|e| e.to_string())
            }
            Some(_) => Err(MOVED.into()),
        }
    }

    fn restore(&self, rel: &str, bytes: &[u8]) -> Result<LocalStat, String> {
        self.put(rel, bytes, None)
    }

    fn preserve(&self, rel: &str, bytes: &[u8]) {
        self.journal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .preserved
            .push((rel.to_owned(), bytes.to_vec()));
    }
}
