//! One sync cycle: read the remote, look at the vault, decide path by path,
//! act, and publish what this device changed.
//!
//! Order matters in two places. Everything that comes *from* the remote is
//! applied before anything goes *to* it, and a version object is always on
//! the remote before the table entry that points at it. The second rule is
//! what makes the write-ownership layout safe without locks: another device
//! either sees no entry, or sees one whose object is there. For the same
//! reason the base only advances once the table shard is on the remote.

use serde::Serialize;

pub use super::actions::FLUX_WINDOW_MS;
use super::cycle::Cycle;
use super::io::{LocalStat, VaultIo};
use super::keys::SyncFilter;
use super::plan::{self, Action, Plan};
use super::remote::{self, RemoteCache, RemoteView};
use super::state::{SyncSettings, SyncState, PAUSE_EMPTY_VAULT, PAUSE_MASS_DELETION};
use super::store::{ObjectStore, StoreError};
use super::ulid;

/// Deletions in one cycle must exceed both this number and half of the last
/// synced set before sync stops and asks.
pub const MASS_DELETION_MIN: usize = 50;

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize)]
pub struct CycleReport {
    pub downloaded: u32,
    pub uploaded: u32,
    pub deleted: u32,
    pub merged: u32,
    pub failed: u32,
    /// Paths whose base moved to a remote version. Counted apart because it
    /// may be all a cycle did: no file moved, yet the state must be saved.
    pub agreed: u32,
    /// Paths created, changed or removed on disk by this cycle.
    pub touched: Vec<String>,
    /// A file was still being written or throttled: look again shortly.
    pub retry_soon: bool,
}

impl CycleReport {
    pub fn changes(&self) -> u32 {
        self.downloaded + self.uploaded + self.deleted + self.merged
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ran(CycleReport),
    /// A safety guard stopped the cycle before anything changed. The string
    /// is the pause reason, which the UI translates.
    Paused(&'static str),
    /// Nothing was changed. `transient` says whether trying again can help.
    Failed {
        message: String,
        transient: bool,
    },
}

/// Run one cycle. `forced` is a sync the user asked for by name: it skips
/// the per-file throttle, but never the "still being written" window.
pub fn run_cycle(
    settings: &mut SyncSettings,
    state: &mut SyncState,
    io: &dyn VaultIo,
    store: &dyn ObjectStore,
    cache: &mut RemoteCache,
    now_ms: u64,
    forced: bool,
) -> Outcome {
    if let Err(e) = store.refresh() {
        return failed(state, now_ms, &e);
    }
    let mut view = match remote::load(store, cache, &settings.device_id) {
        Ok(view) => view,
        Err(remote::LoadError::Store(e)) => return failed(state, now_ms, &e),
        Err(remote::LoadError::Corrupt(message)) => {
            // Half a picture of the remote is worse than none: acting on it
            // is how a sync engine starts deleting the wrong things.
            state.log(now_ms, "error", None, Some(message.clone()));
            return Outcome::Failed {
                message,
                transient: false,
            };
        }
    };
    // Every version written below replaces one of these or comes after it, so
    // its id has to be the greater one whatever this device's clock says.
    if let Some(newest) = view.entries.values().map(|entry| &entry.id).max() {
        ulid::observe(newest);
    }

    let scan = match io.scan(&settings.filter) {
        Ok(scan) => scan,
        // The vault was closed, or sync stopped, before the cycle looked at
        // it. Like a vault that goes away later (`Cycle::fail`), that is not
        // a failure to keep in the log.
        Err(message) if message == super::io::CLOSED => {
            return Outcome::Failed {
                message,
                transient: true,
            };
        }
        Err(message) => return failed(state, now_ms, &StoreError::Io(message)),
    };
    let planned = {
        let mut cycle = Cycle::new(&*settings, state, io, store, now_ms);
        if let Err(e) = cycle.join(&view) {
            return failed(cycle.state, now_ms, &e);
        }
        let repaired = match cycle.repair(&mut view) {
            Ok(repaired) => repaired,
            Err(e) => return failed(cycle.state, now_ms, &e),
        };
        drop(cycle);
        let plan = plan::build(&plan::PlanInput {
            io,
            filter: &settings.filter,
            base: &state.base,
            remote: &view,
            scan: &scan,
            max_bytes: settings.max_file_bytes(),
            now_ms,
            forced,
        });
        (repaired, plan)
    };

    let (repaired, plan) = planned;
    if let Some(guard) = guard(&plan, &scan, &view, state, &settings.filter, now_ms) {
        state.log(now_ms, "paused", None, Some(guard.to_owned()));
        settings.paused = true;
        settings.pause_reason = Some(guard.to_owned());
        return Outcome::Paused(guard);
    }

    let mut cycle = Cycle::new(&*settings, state, io, store, now_ms);
    cycle.dirty = repaired;
    cycle.apply(&view, plan);
    cycle.finish();
    let report = cycle.report.clone();
    drop(cycle);
    // A backend that batches its writes (git) makes the cycle visible here.
    if let Err(e) = store.flush() {
        state.log(now_ms, "publish-failed", None, Some(e.to_string()));
        return Outcome::Failed {
            message: e.to_string(),
            transient: e.is_transient(),
        };
    }
    Outcome::Ran(report)
}

fn failed(state: &mut SyncState, now_ms: u64, error: &StoreError) -> Outcome {
    state.log(now_ms, "error", None, Some(error.to_string()));
    Outcome::Failed {
        message: error.to_string(),
        transient: error.is_transient(),
    }
}

/// The two safety guards, checked before anything is changed. Both exist for
/// the same reason: one accident on one device must never become deletions
/// everywhere.
fn guard(
    plan: &Plan,
    scan: &[LocalStat],
    view: &RemoteView,
    state: &SyncState,
    filter: &SyncFilter,
    now_ms: u64,
) -> Option<&'static str> {
    let synced_before = state
        .base
        .iter()
        .filter(|(path, base)| !base.deleted && filter.allows(path))
        .count();
    // Nothing was ever synced from here, so nothing can have been emptied.
    // A new device with an empty vault downloads normally.
    if synced_before == 0 {
        return None;
    }
    // Obsidian's rule: a vault with no files left while the remote still has
    // some is far more often the wrong folder or an unmounted disk than a
    // deliberate delete-all.
    let remote_has_files = view
        .entries
        .iter()
        .any(|(path, entry)| !entry.deleted && filter.allows(path));
    if scan.is_empty() && remote_has_files && !state.approves(PAUSE_EMPTY_VAULT, now_ms) {
        return Some(PAUSE_EMPTY_VAULT);
    }
    let count = |wanted: fn(&Action) -> bool| {
        plan.items
            .iter()
            .filter(|item| wanted(&item.action))
            .count()
    };
    let tombstones = count(|a| matches!(a, Action::Tombstone { .. }));
    let deletions = count(|a| *a == Action::DeleteLocal);
    let mass = |n: usize| n > MASS_DELETION_MIN && n * 2 > synced_before;
    if (mass(tombstones) || mass(deletions)) && !state.approves(PAUSE_MASS_DELETION, now_ms) {
        return Some(PAUSE_MASS_DELETION);
    }
    None
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "engine_safety_tests.rs"]
mod safety_tests;

#[cfg(test)]
#[path = "engine_case_tests.rs"]
mod case_tests;

#[cfg(test)]
#[path = "engine_name_tests.rs"]
mod name_tests;

#[cfg(test)]
#[path = "engine_race_tests.rs"]
mod race_tests;
