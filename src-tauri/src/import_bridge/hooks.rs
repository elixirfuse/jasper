//! Progress/log hooks that forward an import run to the owning window.
//!
//! Importers can report thousands of items a second; IPC per item would
//! flood the webview. Progress is coalesced to at most one event per
//! [`MIN_INTERVAL`] (plus a final [`EmitHooks::flush`]), and log events stop
//! after [`MAX_LOG_EVENTS`] (the full log is returned by the command).

use jasper_import::{ImportHooks, ImportLogEntry};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PROGRESS_EVENT: &str = "vault://import-progress";
pub const LOG_EVENT: &str = "vault://import-log";
const MIN_INTERVAL: Duration = Duration::from_millis(100);
pub(crate) const MAX_LOG_EVENTS: usize = 500;

/// Sends `(event, payload)` to the window that started the import.
pub type Emit = Box<dyn Fn(&str, Value) + Send + Sync>;

pub struct EmitHooks {
    emit: Emit,
    current: AtomicU64,
    total: AtomicU64,
    status: Mutex<String>,
    last: Mutex<Option<Instant>>,
    logs: AtomicUsize,
}

impl EmitHooks {
    pub fn new(emit: Emit) -> Self {
        Self {
            emit,
            current: AtomicU64::new(0),
            total: AtomicU64::new(0),
            status: Mutex::new(String::new()),
            last: Mutex::new(None),
            logs: AtomicUsize::new(0),
        }
    }

    fn progress_payload(&self) -> Value {
        let status = self
            .status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        json!({
            "current": self.current.load(Ordering::Relaxed),
            "total": self.total.load(Ordering::Relaxed),
            "status": status,
        })
    }

    fn maybe_emit(&self) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        if last.is_some_and(|t| now.duration_since(t) < MIN_INTERVAL) {
            return;
        }
        *last = Some(now);
        drop(last);
        (self.emit)(PROGRESS_EVENT, self.progress_payload());
    }

    /// Emit the latest progress unconditionally (end of run).
    pub fn flush(&self) {
        (self.emit)(PROGRESS_EVENT, self.progress_payload());
    }
}

impl ImportHooks for EmitHooks {
    fn on_status(&self, message: &str) {
        *self.status.lock().unwrap_or_else(|e| e.into_inner()) = message.to_owned();
        self.maybe_emit();
    }

    fn on_progress(&self, current: u64, total: u64) {
        self.current.store(current, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        self.maybe_emit();
    }

    fn on_log(&self, entry: &ImportLogEntry) {
        if self.logs.fetch_add(1, Ordering::Relaxed) >= MAX_LOG_EVENTS {
            return;
        }
        (self.emit)(
            LOG_EVENT,
            serde_json::to_value(super::LogItem::from(entry)).unwrap_or(Value::Null),
        );
    }
}
