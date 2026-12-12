//! Export run context: progress reporting, cancellation, and log entries.

use crate::error::LogOutcome;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One entry in the export run log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportLogEntry {
    pub outcome: LogOutcome,
    pub name: String,
    pub reason: Option<String>,
    pub code: Option<String>,
}

impl ExportLogEntry {
    pub fn message(name: impl Into<String>) -> Self {
        Self {
            outcome: LogOutcome::Message,
            name: name.into(),
            reason: None,
            code: None,
        }
    }

    pub fn skipped(name: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            outcome: LogOutcome::Skipped,
            name: name.into(),
            reason,
            code: None,
        }
    }

    pub fn failed(name: impl Into<String>, reason: Option<String>) -> Self {
        Self {
            outcome: LogOutcome::Failed,
            name: name.into(),
            reason,
            code: None,
        }
    }
}

/// Snapshot of export counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportStats {
    pub notes: u64,
    pub attachments: u64,
    pub checkpoints: u64,
    pub progress_current: u64,
    pub progress_total: u64,
    pub cancelled: bool,
    pub skipped: u64,
    pub failed: u64,
}

/// Optional host callbacks fired during an export run.
pub trait ExportHooks: Send + Sync {
    fn on_status(&self, _message: &str) {}
    fn on_progress(&self, _current: u64, _total: u64) {}
    fn on_log(&self, _entry: &ExportLogEntry) {}
}

/// Shared state for one export run.
#[derive(Default)]
pub struct ExportContext {
    cancelled: AtomicBool,
    notes: AtomicU64,
    attachments: AtomicU64,
    skipped: AtomicU64,
    failed: AtomicU64,
    checkpoints: AtomicU64,
    progress_current: AtomicU64,
    progress_total: AtomicU64,
    log: Mutex<Vec<ExportLogEntry>>,
    status: Mutex<String>,
    hooks: Mutex<Option<Arc<dyn ExportHooks>>>,
}

impl ExportContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_hooks(hooks: Arc<dyn ExportHooks>) -> Self {
        Self {
            hooks: Mutex::new(Some(hooks)),
            ..Self::default()
        }
    }

    pub fn set_hooks(&self, hooks: Arc<dyn ExportHooks>) {
        *self.hooks.lock().unwrap_or_else(|e| e.into_inner()) = Some(hooks);
    }

    pub fn should_stop(&self) -> bool {
        self.checkpoints.fetch_add(1, Ordering::Relaxed);
        self.cancelled.load(Ordering::SeqCst)
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn current_hooks(&self) -> Option<Arc<dyn ExportHooks>> {
        self.hooks.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn status(&self, message: impl Into<String>) {
        let message = message.into();
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = message.clone();
        if let Some(hooks) = self.current_hooks() {
            hooks.on_status(&message);
        }
    }

    pub fn current_status(&self) -> String {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn report_note_success(&self, name: impl Into<String>) {
        self.notes.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ExportLogEntry {
            outcome: LogOutcome::Message,
            name: name.into(),
            reason: None,
            code: Some("export.noteSuccess".to_string()),
        });
    }

    pub fn report_attachment_success(&self, name: impl Into<String>) {
        self.attachments.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ExportLogEntry {
            outcome: LogOutcome::Message,
            name: name.into(),
            reason: None,
            code: Some("export.attachmentSuccess".to_string()),
        });
    }

    pub fn report_message(&self, message: impl Into<String>) {
        self.log_entry(ExportLogEntry::message(message));
    }

    pub fn report_skipped(&self, name: impl Into<String>, reason: Option<String>) {
        self.skipped.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ExportLogEntry::skipped(name, reason));
    }

    pub fn report_failed(&self, name: impl Into<String>, reason: Option<String>) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ExportLogEntry::failed(name, reason));
    }

    pub fn report_failed_err(&self, name: impl Into<String>, err: impl std::fmt::Display) {
        self.report_failed(name, Some(err.to_string()));
    }

    pub fn report_progress(&self, current: u64, total: u64) {
        if total == 0 {
            return;
        }
        self.progress_current.store(current, Ordering::Relaxed);
        self.progress_total.store(total, Ordering::Relaxed);
        if let Some(hooks) = self.current_hooks() {
            hooks.on_progress(current, total);
        }
    }

    pub fn stats(&self) -> ExportStats {
        ExportStats {
            notes: self.notes.load(Ordering::Relaxed),
            attachments: self.attachments.load(Ordering::Relaxed),
            checkpoints: self.checkpoints.load(Ordering::Relaxed),
            progress_current: self.progress_current.load(Ordering::Relaxed),
            progress_total: self.progress_total.load(Ordering::Relaxed),
            cancelled: self.is_cancelled(),
            skipped: self.skipped.load(Ordering::Relaxed),
            failed: self.failed.load(Ordering::Relaxed),
        }
    }

    pub fn log(&self) -> Vec<ExportLogEntry> {
        self.log.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn log_entry(&self, entry: ExportLogEntry) {
        if let Some(hooks) = self.current_hooks() {
            hooks.on_log(&entry);
        }
        self.log
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(entry);
    }
}
