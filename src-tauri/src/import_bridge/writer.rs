//! [`VaultWriter`] adapter that routes the import engine's writes through the
//! session's mutation worker.
//!
//! Path validation and symlink refusal stay in the crate's [`FsVaultWriter`];
//! this layer adds what the app needs on top:
//! - every mutation is submitted as its own job (one item per job, like
//!   `import_dropped_path`), so a long import never trips the worker's 60s
//!   watchdog and editor saves interleave with it;
//! - the caller's `submit` records the watcher echo BEFORE the write;
//! - a write after the vault closed or switched is refused and cancels the run;
//! - dot-prefixed components (`.jasper/`, `.obsidian/`, `.git/`) are refused,
//!   so an export cannot plant plugins, themes or snippets in the vault config.

use jasper_import::{
    normalize_vault_path, FileTimes, FsVaultWriter, ImportContext, ImportError, VaultWriter,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// One filesystem mutation, run on the worker thread.
pub type Job = Box<dyn FnOnce() -> jasper_import::Result<()> + Send>;
/// Runs `job` for vault-relative path `rel`; the app records the watcher echo
/// for `rel` first, then serializes the job through `run_mutation`.
pub type Submit = Box<dyn Fn(&str, Job) -> jasper_import::Result<()> + Send + Sync>;
/// False once the vault this run started on is no longer open in the window.
pub type Alive = Box<dyn Fn() -> bool + Send + Sync>;

pub struct BridgeWriter {
    inner: Arc<FsVaultWriter>,
    submit: Submit,
    alive: Alive,
    ctx: Arc<ImportContext>,
    written: Mutex<Vec<String>>,
}

impl BridgeWriter {
    pub fn new(root: PathBuf, ctx: Arc<ImportContext>, submit: Submit, alive: Alive) -> Self {
        Self {
            inner: Arc::new(FsVaultWriter::new(root)),
            submit,
            alive,
            ctx,
            written: Mutex::new(Vec::new()),
        }
    }

    /// Vault-relative paths of files written by this run, in write order.
    pub fn written(&self) -> Vec<String> {
        self.written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Normalized path for a mutation, or why it must not happen.
    fn check(&self, path: &str) -> jasper_import::Result<String> {
        if !(self.alive)() {
            self.ctx.cancel();
            return Err(ImportError::Cancelled);
        }
        let rel = normalize_vault_path(path)?;
        if rel.split('/').any(|c| c.starts_with('.')) {
            return Err(ImportError::invalid_data(format!(
                "refusing to write a hidden path: {rel:?}"
            )));
        }
        Ok(rel)
    }

    /// [`check`](Self::check) for a path the import is about to create.
    fn check_new(&self, path: &str) -> jasper_import::Result<String> {
        let rel = self.check(path)?;
        crate::security::validate_new_path(self.inner.root(), &rel)
            .map_err(|e| ImportError::invalid_data(e.to_string()))?;
        Ok(rel)
    }
}

impl VaultWriter for BridgeWriter {
    fn exists(&self, path: &str) -> bool {
        self.inner.exists(path)
    }

    fn is_folder(&self, path: &str) -> bool {
        self.inner.is_folder(path)
    }

    fn create_folder(&self, path: &str) -> jasper_import::Result<()> {
        let rel = self.check_new(path)?;
        if rel.is_empty() || self.inner.is_folder(&rel) {
            return Ok(());
        }
        let inner = Arc::clone(&self.inner);
        let p = rel.clone();
        (self.submit)(&rel, Box::new(move || inner.create_folder(&p)))
    }

    fn write_file(&self, path: &str, bytes: &[u8], times: FileTimes) -> jasper_import::Result<()> {
        let rel = self.check_new(path)?;
        let inner = Arc::clone(&self.inner);
        let p = rel.clone();
        // The worker job must be 'static, so the bytes are copied once.
        let data = bytes.to_vec();
        (self.submit)(&rel, Box::new(move || inner.write_file(&p, &data, times)))?;
        self.written
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(rel);
        Ok(())
    }

    fn read_file(&self, path: &str) -> jasper_import::Result<Vec<u8>> {
        let rel = self.check(path)?;
        self.inner.read_file(&rel)
    }

    fn remove_file(&self, path: &str) -> jasper_import::Result<()> {
        let rel = self.check(path)?;
        let inner = Arc::clone(&self.inner);
        let p = rel.clone();
        (self.submit)(&rel, Box::new(move || inner.remove_file(&p)))
    }

    fn list_dir(&self, path: &str) -> Vec<String> {
        self.inner.list_dir(path)
    }

    fn modified_ms(&self, path: &str) -> Option<i64> {
        self.inner.modified_ms(path)
    }

    fn created_ms(&self, path: &str) -> Option<i64> {
        self.inner.created_ms(path)
    }

    fn file_size(&self, path: &str) -> Option<u64> {
        self.inner.file_size(path)
    }
}
