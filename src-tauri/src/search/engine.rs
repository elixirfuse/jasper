//! Vault search: scan every note in parallel, rank the notes, cap the answer.

use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::exclude::is_excluded;
use super::query::ParsedQuery;
use super::scan::{Matcher, NoteHits};
use crate::fsio::collect_md_files;

/// Notes in one answer. A word that is in most of a big vault would otherwise
/// send the webview tens of thousands of rows nobody scrolls through.
const MAX_NOTES: usize = 200;
/// A few threads are enough to keep the disk and the page cache busy.
const MAX_WORKERS: usize = 8;
/// Below this many notes per thread, starting the thread costs more than it saves.
const MIN_NOTES_PER_WORKER: usize = 64;

/// A single search result hit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    /// Vault-relative forward-slashed path.
    pub rel_path: String,
    /// 1-based line number of the match (0 = file-level match, e.g. tag/frontmatter).
    pub line_no: usize,
    /// A short snippet of the matching line (trimmed).
    pub snippet: String,
    /// Which operator(s) caused this hit (comma-separated label).
    pub matched_operator: String,
    /// Relevance of the hit's FILE (see `rank.rs`); every hit of one file
    /// carries the same value. Results arrive pre-sorted by it.
    #[serde(default)]
    pub score: u32,
    /// File mtime, ms since the Unix epoch (0 if unknown). Lets the UI offer
    /// "modified time" sorting without a second stat round trip.
    #[serde(default)]
    pub mtime: u64,
}

/// What a search found.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SearchResults {
    /// The hits of the best [`MAX_NOTES`] notes, a limited number per note.
    pub hits: Vec<SearchHit>,
    /// How many hits there are in the whole vault.
    pub total: usize,
    /// A newer search made this one stop, so `hits` says nothing.
    pub cancelled: bool,
}

/// Search the notes of `root`, except those an `excluded` pattern names.
///
/// Hits are grouped by note and the notes ordered by relevance (see `rank.rs`,
/// highest first; ties keep filesystem walk order). Lines within a note stay in
/// document order. `stop` is asked before each note.
pub fn search_vault(
    root: &Path,
    query: &ParsedQuery,
    excluded: &[String],
    stop: &(dyn Fn() -> bool + Sync),
) -> SearchResults {
    let notes = collect_md_files(root);
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(MAX_WORKERS)
        .min(notes.len() / MIN_NOTES_PER_WORKER + 1);
    search_notes(root, &notes, query, excluded, stop, workers)
}

/// The best notes of one worker, by score and then by place in the walk.
#[derive(Default)]
struct Found {
    notes: Vec<(Reverse<u32>, usize, NoteHits)>,
    total: usize,
}

impl Found {
    fn keep_best(&mut self) {
        self.notes.sort_by_key(|n| (n.0, n.1));
        self.notes.truncate(MAX_NOTES);
    }
}

fn search_notes(
    root: &Path,
    notes: &[PathBuf],
    query: &ParsedQuery,
    excluded: &[String],
    stop: &(dyn Fn() -> bool + Sync),
    workers: usize,
) -> SearchResults {
    let matcher = Matcher::new(query);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut found = Found::default();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(abs) = notes.get(at).filter(|_| !stop()) else {
                found.keep_best();
                return found;
            };
            let Ok(rel) = abs.strip_prefix(root) else {
                continue;
            };
            let rel = rel.to_string_lossy().replace('\\', "/");
            if is_excluded(&rel, excluded) {
                continue;
            }
            if let Some(hits) = matcher.scan(abs, &rel) {
                found.total += hits.total;
                found.notes.push((Reverse(hits.score), at, hits));
                if found.notes.len() >= 2 * MAX_NOTES {
                    found.keep_best();
                }
            }
        }
    };
    let mut found = if workers < 2 {
        work()
    } else {
        std::thread::scope(|scope| {
            let threads: Vec<_> = (0..workers).map(|_| scope.spawn(work)).collect();
            let mut all = Found::default();
            for thread in threads {
                let part = thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                all.total += part.total;
                all.notes.extend(part.notes);
            }
            all.keep_best();
            all
        })
    };
    if stop() {
        return SearchResults {
            cancelled: true,
            ..Default::default()
        };
    }
    for (score, at, note) in &mut found.notes {
        let mtime = mtime_ms(&notes[*at]);
        for hit in &mut note.hits {
            hit.score = score.0;
            hit.mtime = mtime;
        }
    }
    SearchResults {
        hits: found.notes.into_iter().flat_map(|n| n.2.hits).collect(),
        total: found.total,
        cancelled: false,
    }
}

/// File mtime in ms since the Unix epoch, 0 when unavailable.
fn mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64)
}

/// Read a vault-relative file's text only when it is a regular file within
/// `max_bytes`. Bounds memory usage and avoids FIFO deadlocks in search.
pub(super) fn read_capped_text(path: &Path, max_bytes: u64) -> Option<String> {
    match jasper_core::vault_io::read_regular_string_capped(path, max_bytes, "search") {
        Ok(s) => Some(s),
        Err(crate::VaultError::NotFound) => None,
        Err(e) => {
            eprintln!("[search] skipping {}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
