//! Background metadata-index build (fast workspace-first startup).
//!
//! `open_vault` used to run [`MetadataCache::build`] synchronously: it reads,
//! hashes and parses every `.md` file, and as a sync Tauri command it ran on
//! the MAIN thread, so the window froze and nothing painted until the whole
//! vault was indexed. The build now runs on a worker thread after the vault
//! opens and reports progress through events:
//!
//! - `vault://index-progress` `{generation, done, total}` (throttled)
//! - `vault://index-ready`    `{generation, done, total}`
//!
//! Correctness model:
//! - Files are read and parsed WITHOUT the cache lock, on a few threads. The
//!   results go INTO the shared live cache chunk by chunk under the write lock,
//!   after a check that each file is still what was read, instead of building a private cache and swapping it in.
//!   The watcher and save/rename/delete commands write into the same cache, so
//!   any concurrent change is applied to the one cache in some serial order and
//!   nothing is lost (a swap would discard edits made during the build).
//! - Every build is tagged with a generation from [`IndexStatus::begin`]. Each
//!   chunk re-checks the generation UNDER the cache write lock; a vault switch
//!   or close bumps it first and resets the cache second, so a stale build can
//!   never write into the next vault's cache.
//! - While a build is in flight, readers get partial results (the cache as
//!   indexed so far) instead of triggering a second synchronous build; the
//!   frontend re-queries on `vault://index-ready`.

use serde::Serialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use crate::fsio::collect_indexable_files;
use crate::metadata::{scan_files, MetadataCache};

/// Files per round: read and parsed together, then stored under one short write
/// lock. Enough to be worth starting threads for.
const CHUNK: usize = 256;
/// Minimum gap between two progress events (the final one is always sent).
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub const EVENT_PROGRESS: &str = "vault://index-progress";
pub const EVENT_READY: &str = "vault://index-ready";

/// Generation-tagged index state shared by `AppState`, the build thread and
/// the index-dependent commands. Lock-free: plain atomics.
#[derive(Debug, Default)]
pub struct IndexStatus {
    /// Bumped by every vault open (`begin`) and close (`cancel`).
    generation: AtomicU64,
    /// Highest generation whose build finished (or that had nothing to build).
    /// "Ready" means `ready_gen == generation`.
    ready_gen: AtomicU64,
    done: AtomicUsize,
    total: AtomicUsize,
    /// `generation + 1` of the last generation whose FULL build finished
    /// (background or lazy); 0 = none. Not the same as ready: "ready" also
    /// covers "no build ran" (no thread, no vault), where the lazy build in
    /// `with_cache*` still has to run.
    built: AtomicU64,
}

/// Snapshot returned by `get_index_status` and carried by both events.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct IndexProgress {
    pub generation: u64,
    pub done: usize,
    pub total: usize,
    pub indexing: bool,
}

/// What a finished [`run_build`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildOutcome {
    Ready {
        files: usize,
    },
    /// The vault switched or closed mid-build; nothing more was written.
    Stale,
}

/// Event payloads handed to the emitter (Tauri `emit` in production, a
/// collector in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexEvent {
    Progress(IndexProgress),
    Ready(IndexProgress),
}

impl IndexStatus {
    /// Start a new build generation (vault open). Returns the generation the
    /// build must carry. Call BEFORE resetting the cache (see module docs).
    pub fn begin(&self) -> u64 {
        let g = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.done.store(0, Ordering::SeqCst);
        self.total.store(0, Ordering::SeqCst);
        g
    }

    /// Invalidate any in-flight build (vault close/switch). With no vault open
    /// there is nothing to index, so the new generation is immediately ready.
    pub fn cancel(&self) {
        let g = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.ready_gen.fetch_max(g, Ordering::SeqCst);
        self.done.store(0, Ordering::SeqCst);
        self.total.store(0, Ordering::SeqCst);
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// True while the current generation's build has not finished.
    pub fn is_indexing(&self) -> bool {
        self.ready_gen.load(Ordering::SeqCst) != self.generation.load(Ordering::SeqCst)
    }

    fn set_progress(&self, generation: u64, done: usize, total: usize) {
        if self.is_current(generation) {
            self.total.store(total, Ordering::SeqCst);
            self.done.store(done, Ordering::SeqCst);
        }
    }

    /// `fetch_max`, not `store`: a `cancel` racing this call may already have
    /// published a higher ready generation, which must not be rolled back.
    fn mark_ready(&self, generation: u64) {
        self.ready_gen.fetch_max(generation, Ordering::SeqCst);
    }

    /// A full build of `generation` finished, so its cache is complete even
    /// when it holds no file (a vault with no notes). `fetch_max`: a late
    /// build of an older generation never hides a newer one's.
    pub fn mark_built(&self, generation: u64) {
        self.built.fetch_max(generation + 1, Ordering::SeqCst);
    }

    /// True once the CURRENT generation's cache came from a full build. An
    /// empty cache is then "no notes", not "cold".
    pub fn is_built(&self) -> bool {
        self.built.load(Ordering::SeqCst) == self.generation.load(Ordering::SeqCst) + 1
    }

    pub fn progress(&self) -> IndexProgress {
        IndexProgress {
            generation: self.generation.load(Ordering::SeqCst),
            done: self.done.load(Ordering::SeqCst),
            total: self.total.load(Ordering::SeqCst),
            indexing: self.is_indexing(),
        }
    }
}

fn rel_of(root: &Path, abs: &Path) -> Option<String> {
    abs.strip_prefix(root)
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
}

/// Index every `.md` file under `root` into `cache`, chunk by chunk, for build
/// `generation`. Synchronous and Tauri-free so it is unit-testable; production
/// runs it on a worker thread via [`spawn_build`].
pub fn run_build(
    root: &Path,
    generation: u64,
    cache: &RwLock<MetadataCache>,
    status: &IndexStatus,
    mut emit: impl FnMut(IndexEvent),
) -> BuildOutcome {
    let rels: Vec<String> = collect_indexable_files(root)
        .iter()
        .filter_map(|abs| rel_of(root, abs))
        .collect();
    let total = rels.len();
    if !status.is_current(generation) {
        return BuildOutcome::Stale;
    }
    status.set_progress(generation, 0, total);
    emit(IndexEvent::Progress(progress_of(
        generation, 0, total, true,
    )));

    let mut done = 0usize;
    let mut last_emit = Instant::now();
    for chunk in rels.chunks(CHUNK) {
        let scans = scan_files(root, chunk);
        {
            let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
            if !status.is_current(generation) {
                return BuildOutcome::Stale;
            }
            for (rel, scanned) in chunk.iter().zip(scans) {
                // A parse panic on one attacker-written file must not kill the
                // build (and leave the index "indexing" forever). The scan guards
                // against it; this covers a file that changed and is read again.
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    c.store_if_current(root, rel, scanned?)
                }));
                match res {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => eprintln!("[indexer] index {rel} failed: {e:?}"),
                    Err(_) => eprintln!("[indexer] panic indexing {rel}; skipped"),
                }
            }
        }
        done += chunk.len();
        status.set_progress(generation, done, total);
        if last_emit.elapsed() >= PROGRESS_INTERVAL && done < total {
            last_emit = Instant::now();
            emit(IndexEvent::Progress(progress_of(
                generation, done, total, true,
            )));
        }
    }

    {
        let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
        if !status.is_current(generation) {
            return BuildOutcome::Stale;
        }
        c.recompute_links();
        // Marked under the lock so a reader that sees "ready" also sees the
        // recomputed link maps. Built first: a reader must never see "ready,
        // empty, not built" and start a second, synchronous build.
        status.mark_built(generation);
        status.mark_ready(generation);
    }
    emit(IndexEvent::Ready(progress_of(
        generation, total, total, false,
    )));
    BuildOutcome::Ready { files: total }
}

fn progress_of(generation: u64, done: usize, total: usize, indexing: bool) -> IndexProgress {
    IndexProgress {
        generation,
        done,
        total,
        indexing,
    }
}

/// Run [`run_build`] on a detached worker thread, emitting the progress/ready
/// events to the windows of the session owned by `owner`. The thread only reads files under `root` (via the
/// containment-checked `index_path_no_recompute`) and writes the cache.
pub fn spawn_build(
    app: tauri::AppHandle,
    owner: String,
    root: PathBuf,
    generation: u64,
    cache: Arc<RwLock<MetadataCache>>,
    status: Arc<IndexStatus>,
) {
    let status_for_err = Arc::clone(&status);
    let spawned = std::thread::Builder::new()
        .name("jasper-indexer".into())
        .spawn(move || {
            let outcome = run_build(&root, generation, &cache, &status, |ev| {
                let (name, payload) = match ev {
                    IndexEvent::Progress(p) => (EVENT_PROGRESS, p),
                    IndexEvent::Ready(p) => (EVENT_READY, p),
                };
                if let Err(e) = crate::session::emit_to_session(&app, &owner, name, payload) {
                    eprintln!("[indexer] emit {name} failed: {e:?}");
                }
            });
            if outcome == BuildOutcome::Stale {
                eprintln!("[indexer] build generation {generation} superseded; discarded");
            }
        });
    if let Err(e) = spawned {
        // No thread = no build. Mark ready so readers fall back to the lazy
        // synchronous build in `with_cache*` instead of waiting forever.
        eprintln!("[indexer] failed to spawn build thread: {e:?}");
        status_for_err.mark_ready(generation);
    }
}

#[cfg(test)]
#[path = "indexer_tests.rs"]
mod tests;
