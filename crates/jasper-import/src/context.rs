//! Import run context: progress reporting, cancellation, and the run log.
//!
//! Mirrors the lifecycle of an import run: importers call [`status`],
//! [`report_progress`], and the `report_*` methods as they work, and poll
//! [`should_stop`] at item boundaries so a cancelled run finishes quickly.
//! Hosts receive events through the optional [`ImportHooks`] callback
//! object (the FFI layer converts these into C function pointers).

use crate::error::LogOutcome;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One entry in the import log.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ImportLogEntry {
    pub outcome: LogOutcome,
    /// Affected item, or the standalone message for [`LogOutcome::Message`].
    pub name: String,
    /// Human-readable failure/skip reason, when present.
    pub reason: Option<String>,
    /// Stable event code (e.g. `csv.rowSkipped`) so hosts can localize;
    /// `None` for importer-authored plain messages.
    pub code: Option<String>,
}

impl ImportLogEntry {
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

    /// Attach a stable event code for host-side localization.
    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }
}

/// Snapshot of run counters, returned by [`ImportContext::stats`].
/// Serialized in the FFI run-result JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ImportStats {
    pub notes: u64,
    pub attachments: u64,
    pub checkpoints: u64,
    pub progress_current: u64,
    pub progress_total: u64,
    pub cancelled: bool,
    /// Number of skipped and failed items respectively.
    pub skipped: u64,
    pub failed: u64,
}

/// Optional host callbacks fired during an import run.
///
/// All methods have empty defaults; implement only what the host needs.
/// Implementations must be cheap and non-blocking.
pub trait ImportHooks: Send + Sync {
    /// A human-readable status line changed.
    fn on_status(&self, _message: &str) {}
    /// Overall progress changed.
    fn on_progress(&self, _current: u64, _total: u64) {}
    /// A log entry (success/skip/failure/message) was recorded.
    fn on_log(&self, _entry: &ImportLogEntry) {}
}

/// State shared between an importer and the host for one import run.
#[derive(Default)]
pub struct ImportContext {
    cancelled: AtomicBool,
    notes: AtomicU64,
    attachments: AtomicU64,
    skipped: AtomicU64,
    failed: AtomicU64,
    checkpoints: AtomicU64,
    progress_current: AtomicU64,
    progress_total: AtomicU64,
    log: Mutex<Vec<ImportLogEntry>>,
    log_truncated: AtomicBool,
    status: Mutex<String>,
    hooks: Mutex<Option<Arc<dyn ImportHooks>>>,
}

impl ImportContext {
    /// A context with no hooks.
    pub fn new() -> Self {
        Self::default()
    }

    /// A context wired to a hooks object (also available on the FFI path).
    pub fn with_hooks(hooks: Arc<dyn ImportHooks>) -> Self {
        Self {
            hooks: Mutex::new(Some(hooks)),
            ..Self::default()
        }
    }

    /// Attach hooks to an existing context.
    pub fn set_hooks(&self, hooks: Arc<dyn ImportHooks>) {
        *self.hooks.lock().unwrap() = Some(hooks);
    }

    /// True when the host asked to cancel. Importers poll this between
    /// items and return early.
    pub fn should_stop(&self) -> bool {
        self.checkpoints.fetch_add(1, Ordering::Relaxed);
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Ask the run to stop at the next checkpoint.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    /// Whether cancellation was requested.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// The attached hooks, cloned out so no lock is held while they run: a
    /// hook that calls back into this context would otherwise deadlock on
    /// the hooks mutex, and a panicking hook would poison it.
    fn current_hooks(&self) -> Option<Arc<dyn ImportHooks>> {
        self.hooks.lock().unwrap().clone()
    }

    /// Publish a status line describing current activity.
    pub fn status(&self, message: impl Into<String>) {
        let message = message.into();
        *self.status.lock().unwrap() = message.clone();
        if let Some(hooks) = self.current_hooks() {
            hooks.on_status(&message);
        }
    }

    /// The most recent status line.
    pub fn current_status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    /// Record one successfully imported note.
    pub fn report_note_success(&self, name: impl Into<String>) {
        self.notes.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ImportLogEntry {
            outcome: crate::error::LogOutcome::Message,
            name: name.into(),
            reason: None,
            code: Some("import.noteSuccess".to_string()),
        });
    }

    /// Record one successfully imported attachment.
    pub fn report_attachment_success(&self, name: impl Into<String>) {
        self.attachments.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ImportLogEntry {
            outcome: crate::error::LogOutcome::Message,
            name: name.into(),
            reason: None,
            code: Some("import.attachmentSuccess".to_string()),
        });
    }

    /// Record a standalone informational message.
    pub fn report_message(&self, message: impl Into<String>) {
        self.log_entry(ImportLogEntry::message(message));
    }

    /// Record a skipped item with an optional reason.
    pub fn report_skipped(&self, name: impl Into<String>, reason: Option<String>) {
        self.skipped.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ImportLogEntry::skipped(name, reason));
    }

    /// Record a failed item with an optional reason.
    pub fn report_failed(&self, name: impl Into<String>, reason: Option<String>) {
        self.failed.fetch_add(1, Ordering::Relaxed);
        self.log_entry(ImportLogEntry::failed(name, reason));
    }

    /// Record a failed item from an error value.
    pub fn report_failed_err(&self, name: impl Into<String>, err: impl std::fmt::Display) {
        self.report_failed(name, Some(err.to_string()));
    }

    /// Update overall progress. Non-positive totals are ignored, matching
    /// the reference behavior of dividing by the total.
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

    /// Snapshot of counters and the full log.
    pub fn stats(&self) -> ImportStats {
        ImportStats {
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

    /// The full log accumulated so far.
    pub fn log(&self) -> Vec<ImportLogEntry> {
        self.log.lock().unwrap().clone()
    }

    /// Whether the log had to drop entries. The counters in [`Self::stats`]
    /// still include them.
    pub fn log_truncated(&self) -> bool {
        self.log_truncated.load(Ordering::Relaxed)
    }

    fn log_entry(&self, entry: ImportLogEntry) {
        const MAX_LOG_ENTRIES: usize = 10_000;
        /// Dropped together, so a full log is not searched for every entry.
        const DROPPED_AT_ONCE: usize = MAX_LOG_ENTRIES / 10;
        if let Some(hooks) = self.current_hooks() {
            hooks.on_log(&entry);
        }
        let mut log = self.log.lock().unwrap();
        if log.len() >= MAX_LOG_ENTRIES {
            self.log_truncated.store(true, Ordering::Relaxed);
            // The oldest messages go first: what a user has to look into is
            // the failed and skipped items, not the many that went well.
            let mut to_drop = DROPPED_AT_ONCE;
            log.retain(|entry| {
                let drop = to_drop > 0 && entry.outcome == LogOutcome::Message;
                to_drop -= usize::from(drop);
                !drop
            });
            log.drain(..to_drop);
        }
        log.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct CountingHooks {
        logs: AtomicUsize,
        statuses: AtomicUsize,
    }

    impl CountingHooks {
        fn new() -> Self {
            Self {
                logs: AtomicUsize::new(0),
                statuses: AtomicUsize::new(0),
            }
        }
    }

    impl ImportHooks for CountingHooks {
        fn on_status(&self, _message: &str) {
            self.statuses.fetch_add(1, Ordering::SeqCst);
        }
        fn on_log(&self, _entry: &ImportLogEntry) {
            self.logs.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn counters_and_cancellation() {
        let ctx = ImportContext::new();
        assert!(!ctx.should_stop());
        ctx.cancel();
        assert!(ctx.should_stop());
        assert!(ctx.is_cancelled());

        ctx.report_note_success("a.md");
        ctx.report_attachment_success("img.png");
        ctx.report_skipped("b.md", Some("empty".into()));
        ctx.report_failed("c.md", Some("boom".into()));
        let stats = ctx.stats();
        assert_eq!(stats.notes, 1);
        assert_eq!(stats.attachments, 1);
        assert_eq!(stats.skipped, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(ctx.log().len(), 4);
    }

    #[test]
    fn hooks_fire() {
        let hooks = Arc::new(CountingHooks::new());
        let ctx = ImportContext::with_hooks(hooks.clone());
        ctx.status("working");
        ctx.report_note_success("n");
        assert_eq!(hooks.statuses.load(Ordering::SeqCst), 1);
        assert_eq!(hooks.logs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn progress_ignores_zero_total() {
        let ctx = ImportContext::new();
        ctx.report_progress(5, 0);
        assert_eq!(ctx.stats().progress_total, 0);
        ctx.report_progress(5, 10);
        assert_eq!(ctx.stats().progress_current, 5);
        assert_eq!(ctx.stats().progress_total, 10);
    }

    /// A hook that calls back into the context it is attached to, the way
    /// an FFI host relaying events through its own logging might.
    struct ReentrantHooks {
        ctx: std::sync::OnceLock<std::sync::Weak<ImportContext>>,
    }

    impl ImportHooks for ReentrantHooks {
        fn on_status(&self, message: &str) {
            if let Some(ctx) = self.ctx.get().and_then(|w| w.upgrade()) {
                ctx.report_message(format!("status: {message}"));
                ctx.report_progress(1, 2);
            }
        }
    }

    #[test]
    fn hooks_may_call_back_into_the_context() {
        // The hooks mutex was held across the callback, so a re-entrant
        // call locked it again on the same thread and deadlocked.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let hooks = Arc::new(ReentrantHooks {
                ctx: std::sync::OnceLock::new(),
            });
            let ctx = Arc::new(ImportContext::with_hooks(hooks.clone()));
            let _ = hooks.ctx.set(Arc::downgrade(&ctx));
            ctx.status("working");
            let _ = done_tx.send(ctx.log().len());
        });
        let logged = done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("re-entrant hook deadlocked the context");
        assert_eq!(logged, 1);
    }

    struct PanickingHooks;

    impl ImportHooks for PanickingHooks {
        fn on_status(&self, _message: &str) {
            panic!("host hook failed");
        }
    }

    #[test]
    fn a_full_log_drops_messages_before_failures() {
        let ctx = ImportContext::new();
        ctx.report_failed("first.md", None);
        assert!(!ctx.log_truncated());
        for i in 0..25_000 {
            ctx.report_note_success(format!("{i}.md"));
        }
        let log = ctx.log();
        assert!(ctx.log_truncated());
        assert!(log.len() <= 10_000, "{}", log.len());
        assert_eq!(log[0].name, "first.md");
        assert_eq!(log.last().unwrap().name, "24999.md");
        // Also when fewer messages are left than have to go.
        let ctx = ImportContext::new();
        for i in 0..9_500 {
            ctx.report_failed(format!("{i}.md"), None);
        }
        for i in 0..501 {
            ctx.report_note_success(format!("{i}.md"));
        }
        let failed = |entry: &&ImportLogEntry| entry.outcome == LogOutcome::Failed;
        assert_eq!(ctx.log().iter().filter(failed).count(), 9_000);
        assert_eq!(ctx.log().len(), 9_001);
        // Failures alone cannot grow it either; the newest stay.
        for i in 0..25_000 {
            ctx.report_failed(format!("{i}.md"), None);
        }
        let log = ctx.log();
        assert!(log.len() <= 10_000, "{}", log.len());
        assert_eq!(log.last().unwrap().outcome, LogOutcome::Failed);
    }

    #[test]
    fn a_panicking_hook_does_not_poison_the_context() {
        // A panic while the hooks guard was held poisoned it, and every later
        // `lock().unwrap()` on the context then panicked too.
        let ctx = ImportContext::with_hooks(Arc::new(PanickingHooks));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ctx.status("x")));
        assert!(caught.is_err());
        ctx.report_message("still usable");
        ctx.report_progress(1, 1);
        assert_eq!(ctx.log().len(), 1);
        assert_eq!(ctx.current_status(), "x");
    }
}
