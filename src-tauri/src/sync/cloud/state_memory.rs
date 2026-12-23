//! This device's memory of the remote: the state the engine compares
//! disk and remote against, and the log of what the cycles did.
//! See [`super::state`]; [`super::state_files`] reads and writes it.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

use super::super::keys::{is_device_id, is_syncable};
use super::super::object::is_hash;
use super::super::tables::TableEntry;
use super::super::ulid;
use super::{MAX_LOG_ENTRIES, MAX_LOG_TEXT};

/// A version another one replaced, by id and by where its object lives.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Origin {
    pub id: String,
    pub dev: String,
    pub hash: String,
}

impl Origin {
    pub fn of(remote: &super::super::remote::RemoteEntry) -> Self {
        Self {
            id: remote.id.clone(),
            dev: remote.dev.clone(),
            hash: remote.hash.clone(),
        }
    }
}

/// The remote state of one path as this device last agreed to it: the
/// engine's "base". Comparing base, disk and remote decides every action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BaseEntry {
    /// ULID of the version last agreed on.
    pub id: String,
    /// SHA-256 hex of its content; empty for a tombstone.
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub mtime: u64,
    #[serde(default)]
    pub deleted: bool,
    /// The device that wrote that version, i.e. where its object lives.
    #[serde(default)]
    pub dev: String,
    /// Local size and mtime at the time we agreed. While they still match,
    /// the file is known to be unchanged without reading it.
    #[serde(default)]
    pub lsize: u64,
    #[serde(default)]
    pub lmtime: u64,
    /// When this path was last synced in either direction, for the per-file
    /// throttle.
    #[serde(default)]
    pub synced_ms: u64,
    /// Set when the agreed version is this device's own upload: the version
    /// that upload replaced. Two devices can change a file at the same
    /// moment and both upload before either sees the other; when the other
    /// version then arrives, this is what the two can still be merged
    /// against. Without a server to reject the second upload, it is the only
    /// record that the two never saw each other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub ts: u64,
    /// A stable key the UI translates (`sync.log.<code>`), never a sentence:
    /// the log is shown in every language Jasper ships.
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Shown as is: an error message, a second path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// How many files a per-cycle summary line covers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default)]
    pub error: bool,
}

/// A safety pause the user chose to override. It covers that one guard and
/// for ten minutes only, so an override granted for an empty vault cannot
/// quietly approve a mass deletion an hour later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub guard: String,
    pub until_ms: u64,
}

/// This device's memory of the remote. Losing it is not fatal (the next
/// cycle re-derives everything from the device tables), but a silently reset
/// base would make a full vault look brand new, so a corrupt file is an
/// error rather than a fresh start.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub base: BTreeMap<String, BaseEntry>,
    /// This device's table exactly as other devices read it: only paths whose
    /// newest version is this device's.
    #[serde(default)]
    pub mine: BTreeMap<String, TableEntry>,
    #[serde(default)]
    pub log: VecDeque<LogEntry>,
    #[serde(default)]
    pub last_sync_ms: u64,
    #[serde(default)]
    pub last_gc_ms: u64,
    /// Set once this device's index (`devices/<id>.json`) has been written.
    #[serde(default)]
    pub joined: bool,
    /// How far the current pass of the retention cleanup got: the last path
    /// it looked at. `None` when no pass is in progress.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gc_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved: Option<Approval>,
}

/// A detail as the log keeps it. Whoever looks for a line that is there
/// already has to compare this, not the whole text.
pub fn log_detail(detail: &str) -> String {
    detail.chars().take(MAX_LOG_TEXT).collect()
}

impl SyncState {
    pub fn log(&mut self, now_ms: u64, code: &str, path: Option<&str>, detail: Option<String>) {
        let error = code.ends_with("-failed") || code == "error";
        let detail = detail.map(|d| log_detail(&d));
        let same = |last: &LogEntry| {
            last.code == code
                && last.path.as_deref() == path
                && last.detail == detail
                && last.error == error
        };
        if self.log.back().is_some_and(same) {
            // Do not fill the log with the same line repeated.
            if let Some(last) = self.log.back_mut() {
                last.ts = now_ms;
            }
            return;
        }
        self.log.push_back(LogEntry {
            ts: now_ms,
            code: code.to_owned(),
            path: path.map(str::to_owned),
            detail,
            count: None,
            error,
        });
        while self.log.len() > MAX_LOG_ENTRIES {
            self.log.pop_front();
        }
    }

    /// One line for a number of files that all had the same outcome. Cycles
    /// in a row that did the same add up in one line: an hour of editing one
    /// note would otherwise push everything else out of the log.
    pub fn log_count(&mut self, now_ms: u64, code: &str, count: usize) {
        let count = u32::try_from(count).unwrap_or(u32::MAX);
        let same =
            |last: &LogEntry| last.code == code && last.path.is_none() && last.detail.is_none();
        let before = self
            .log
            .back()
            .filter(|last| same(last))
            .and_then(|last| last.count)
            .unwrap_or(0);
        self.log(now_ms, code, None, None);
        if let Some(last) = self.log.back_mut() {
            last.count = Some(before.saturating_add(count));
        }
    }

    /// Whether the user overrode this guard recently enough for it to count.
    pub fn approves(&self, guard: &str, now_ms: u64) -> bool {
        self.approved
            .as_ref()
            .is_some_and(|a| a.guard == guard && now_ms < a.until_ms)
    }

    /// Drop anything a corrupted or hand-edited file may have smuggled in.
    /// Entries are keyed by path and name other objects by id; both must be
    /// well-formed before the engine can act on them.
    pub fn sanitize(&mut self) {
        self.base.retain(|path, entry| {
            is_syncable(path)
                && ulid::is_valid(&entry.id)
                && is_device_id(&entry.dev)
                && entry.origin.as_ref().is_none_or(|o| {
                    ulid::is_valid(&o.id) && is_device_id(&o.dev) && is_hash(&o.hash)
                })
        });
        self.gc_cursor.take_if(|cursor| !is_syncable(cursor));
        self.mine.retain(|path, entry| {
            is_syncable(path)
                && ulid::is_valid(&entry.id)
                && (entry.deleted == entry.hash.is_empty())
        });
    }
}
