//! Bring the metadata cache up to date with one batch of outside changes.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::RwLock;

use super::{WatchGen, WATCHER_REBUILD_THRESHOLD};
use crate::metadata::MetadataCache;

fn is_indexable(rel: &str) -> bool {
    rel.ends_with(".md") || rel.ends_with(".canvas")
}

/// Paths whose cache entry has to be read again or dropped. The event kind is
/// only a hint, the disk decides: an atomic save arrives as "renamed" (or as
/// a removal plus a creation), a rename names either side, and moving a
/// folder names the folder alone, never the notes in it.
fn affected_paths(
    root: &Path,
    cache: &RwLock<MetadataCache>,
    batch: &[(&'static str, String)],
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (kind, rel) in batch {
        if is_indexable(rel) {
            out.insert(rel.clone());
            continue;
        }
        let abs = root.join(rel);
        // Not following links: the index never walks into a linked folder.
        let is_dir = std::fs::symlink_metadata(&abs).is_ok_and(|m| m.is_dir());
        // A folder is "modified" by every change inside it, and those have
        // events of their own.
        if is_dir && *kind == "modified" {
            continue;
        }
        if is_dir {
            out.extend(
                jasper_core::vault_io::collect_indexable_files(&abs)
                    .iter()
                    .filter_map(|p| p.strip_prefix(root).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/")),
            );
        }
        // Notes the index has in there: the folder is gone or was replaced.
        let prefix = if rel.is_empty() {
            String::new()
        } else {
            format!("{rel}/")
        };
        let c = cache.read().unwrap_or_else(|e| e.into_inner());
        out.extend(c.files.keys().filter(|k| k.starts_with(&prefix)).cloned());
    }
    out
}

/// Whether every folder and the file of `rel` are on disk under these names,
/// letter for letter. A folder that cannot be listed counts as a yes.
fn is_spelled_like_disk(root: &Path, rel: &str) -> bool {
    root.join(rel)
        .ancestors()
        .take_while(|p| *p != root)
        .all(|p| crate::fsio::has_exact_name(p).unwrap_or(true))
}

/// Drop the old spelling after a case-only rename. On a disk that ignores case
/// it still opens the file, so it does not look gone. Only entries that differ
/// from another one by case alone cost a look at the disk.
fn drop_old_spellings(
    root: &Path,
    cache: &RwLock<MetadataCache>,
    paths: &BTreeSet<String>,
    gen: &WatchGen,
) {
    let mut twins: HashMap<String, Vec<String>> =
        paths.iter().map(|p| (p.to_lowercase(), vec![])).collect();
    for key in cache.read().unwrap_or_else(|e| e.into_inner()).files.keys() {
        if let Some(keys) = twins.get_mut(&key.to_lowercase()) {
            keys.push(key.clone());
        }
    }
    let mut old = Vec::new();
    for keys in twins.into_values().filter(|keys| keys.len() > 1) {
        let (real, stale): (Vec<_>, Vec<_>) = keys
            .into_iter()
            .partition(|rel| is_spelled_like_disk(root, rel));
        // None matching says nothing about which of them is right.
        if !real.is_empty() {
            old.extend(stale);
        }
    }
    if old.is_empty() {
        return;
    }
    let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
    if gen.live() {
        for rel in &old {
            c.remove_path_no_recompute(rel);
        }
        c.recompute_links();
    }
}

/// Bring the metadata cache up to date with one echo-filtered batch. Every
/// cache write re-checks `gen` under the write lock.
pub(crate) fn reindex_batch(
    root: &Path,
    cache: &RwLock<MetadataCache>,
    to_emit: &[(&'static str, String)],
    gen: &WatchGen,
) {
    // An unmounted vault is not a vault whose notes were all deleted.
    if !root.is_dir() {
        return;
    }
    let paths = affected_paths(root, cache, to_emit);
    // #9: a bulk external change (git checkout, sync client writing
    // hundreds of files) can flood one batch. Reindexing file-by-file
    // serializes N lock+read cycles against every backlinks/graph/bases
    // command; above a threshold do ONE full rebuild under a single lock.
    // ponytail: fixed threshold; make adaptive only if bulk-change latency shows up.
    if paths.len() > WATCHER_REBUILD_THRESHOLD {
        // #8: catch_unwind so a parse panic on one attacker-written file
        // can't unwind out of the debouncer callback and silently kill
        // watching for the rest of the session.
        let res =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match MetadataCache::build(
                root,
            ) {
                Ok(fresh) => {
                    let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
                    if gen.live() {
                        *c = fresh;
                    }
                }
                Err(e) => eprintln!("[watcher] bulk cache rebuild failed: {e:?}"),
            }));
        if res.is_err() {
            eprintln!("[watcher] panic during bulk cache rebuild; watcher stays alive");
        }
        return;
    }
    for rel in &paths {
        // #8: same catch_unwind guard: a panic in index_path/parse
        // (deep nesting, etc. on a synced/attacker-written file) must
        // not unwind out of this callback and kill file watching.
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let gone = matches!(
                std::fs::symlink_metadata(root.join(rel)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound
            );
            let mut c = cache.write().unwrap_or_else(|e| e.into_inner());
            if !gen.live() {
                return;
            }
            if gone {
                if c.files.contains_key(rel) {
                    c.remove_path(rel);
                }
            } else if let Err(e) = c.index_path(root, rel) {
                eprintln!("[watcher] cache reindex of {rel} failed: {e:?}");
            }
        }));
        if res.is_err() {
            eprintln!("[watcher] panic reindexing {rel}; watcher stays alive");
        }
    }
    drop_old_spellings(root, cache, &paths, gen);
}
