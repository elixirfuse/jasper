//! Cached list of every vault file (notes, canvases, attachments).
//!
//! Link resolution for render/click needs the whole file set, not just the
//! `.md` metadata cache. Walking the vault on every `render_markdown` /
//! `resolve_wikilink` call made each sidebar refresh cost N disk walks, so the
//! list is built once and invalidated when the file SET may have changed.
//!
//! Correctness model:
//! - The entry is keyed by root, so a vault switch can never serve the
//!   previous vault's list even if no one invalidated it.
//! - Every invalidation bumps a generation. A reader that walked the disk only
//!   stores its result if the generation did not move during the walk, so a
//!   mutation racing a slow walk cannot leave a stale list cached.
//! - Content-only edits (`modified` on a known, still-present file) keep the
//!   list: they do not change which files exist.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Default)]
struct Inner {
    generation: u64,
    entry: Option<(PathBuf, Arc<Vec<String>>)>,
}

/// Thread-safe, lazily built vault file list. See module docs.
#[derive(Debug, Default)]
pub struct FileIndex {
    inner: Mutex<Inner>,
}

impl FileIndex {
    pub fn new() -> Self {
        Self::default()
    }

    /// The cached list for `root`, or a fresh disk walk (cached if nothing
    /// invalidated the index meanwhile).
    pub fn get(&self, root: &Path) -> Arc<Vec<String>> {
        self.get_with(root, crate::vault_io::collect_all_files)
    }

    /// [`get`](Self::get) with an injectable walker (tests).
    pub fn get_with(
        &self,
        root: &Path,
        walk: impl FnOnce(&Path) -> Vec<String>,
    ) -> Arc<Vec<String>> {
        let generation = {
            let g = self.lock();
            if let Some((r, list)) = &g.entry {
                if r == root {
                    return Arc::clone(list);
                }
            }
            g.generation
        };
        // Walk outside the lock: a large vault walk must not block
        // invalidations (which run on the mutation and watcher paths).
        let list = Arc::new(walk(root));
        let mut g = self.lock();
        if g.generation == generation {
            g.entry = Some((root.to_path_buf(), Arc::clone(&list)));
        }
        list
    }

    /// Drop the cached list (file created, removed, renamed, or unknown op).
    pub fn invalidate(&self) {
        let mut g = self.lock();
        g.generation = g.generation.wrapping_add(1);
        g.entry = None;
    }

    /// Apply one debounced watcher batch of `(kind, rel_path)` pairs.
    ///
    /// Dot-prefixed paths (`.git`, `.jasper`, `.obsidian`) are never in the
    /// list, so churn there is ignored. A `modified` event keeps the list only
    /// when the path is already listed and still a file on disk; some
    /// platforms report creates/deletes as generic modifications.
    pub fn apply_batch<'a, I>(&self, root: &Path, batch: I)
    where
        I: IntoIterator<Item = (&'a str, &'a str)>,
    {
        let mut g = self.lock();
        let stale = match &g.entry {
            Some((cached_root, list)) if cached_root == root => {
                batch.into_iter().any(|(kind, rel)| {
                    // Linear `contains`: the list is in walk order, not
                    // globally sorted, and a batch is small next to the disk
                    // walk it saves.
                    !is_hidden(rel)
                        && (kind != "modified"
                            || !root.join(rel).is_file()
                            || !list.iter().any(|p| p == rel))
                })
            }
            // Nothing cached for this root, but a `get` may be walking right
            // now; without a generation bump it would cache a list from
            // before this change (e.g. missing a just-created file).
            _ => batch.into_iter().any(|(_, rel)| !is_hidden(rel)),
        };
        if stale {
            g.generation = g.generation.wrapping_add(1);
            g.entry = None;
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        // Poison-tolerant: the guarded data is a plain cache.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

fn is_hidden(rel: &str) -> bool {
    rel.split(['/', '\\']).any(|c| c.starts_with('.'))
}

#[cfg(test)]
#[path = "file_index_tests.rs"]
mod tests;
