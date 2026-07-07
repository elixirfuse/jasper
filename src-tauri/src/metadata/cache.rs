use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::parser::{hex_encode, parse_one};
use super::resolver::resolve_target;
use crate::fsio::collect_md_files;
use crate::fsio::VaultError;

/// File fingerprint: enough to detect a content change without re-parsing.
#[derive(Debug, Clone, PartialEq)]
pub struct FileMeta {
    pub mtime: u128,
    pub size: u64,
    /// Hex SHA-256 of the file contents (dedup key for [`FileMetadata`]).
    pub hash: String,
}

/// One `[[wikilink]]` occurrence with its source line.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRef {
    /// Raw target text between `[[` and `]]` (alias stripped, not resolved).
    pub link: String,
    /// Display text (the alias side, or the target if none).
    pub display: String,
    /// 1-based source line number.
    pub line: usize,
}

/// Parsed metadata for a single file's content (deduplicated by hash).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileMetadata {
    pub links: Vec<LinkRef>,
    pub tags: Vec<String>,
    pub frontmatter: Option<HashMap<String, String>>,
}

/// A single backlink hit returned to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BacklinkHit {
    pub source_path: String,
    pub line_no: usize,
    pub link_text: String,
    pub snippet: String,
}

/// The in-memory metadata cache.
///
/// `files` maps every `.md` path to its fingerprint; `meta` deduplicates the
/// parsed metadata by content hash. `resolved`/`unresolved` are the link maps
/// (source path -> target path / link text -> count). Backlinks are derived
/// on demand from these maps rather than stored as an inverse index.
#[derive(Debug, Default, Clone)]
pub struct MetadataCache {
    pub files: HashMap<String, FileMeta>,
    pub meta: HashMap<String, FileMetadata>,
    pub resolved: HashMap<String, HashMap<String, usize>>,
    pub unresolved: HashMap<String, HashMap<String, usize>>,
    /// Reverse link index: lowercased resolved-target path -> every backlink
    /// hit pointing at it. Maintained by `recompute_links`/`recompute_source`
    /// (which already resolve every link) so `backlinks()` is O(hits) instead
    /// of re-resolving the whole vault's links on every note open.
    pub backlink_index: HashMap<String, Vec<BacklinkHit>>,
}

impl MetadataCache {
    /// Build a fresh cache by walking every `.md` file under `root`.
    ///
    /// Indexes every file WITHOUT recomputing the link maps per file, then
    /// recomputes once at the end — O(N + total_links) instead of the old
    /// O(N × total_links) (a full link-map rebuild after each of N files).
    pub fn build(root: &Path) -> Result<Self, VaultError> {
        let mut cache = Self::default();
        for abs in collect_md_files(root) {
            let rel = abs
                .strip_prefix(root)
                .map_err(|_| VaultError::OutsideVault)?
                .to_string_lossy()
                .replace('\\', "/");
            cache.index_path_no_recompute(root, &rel)?;
        }
        cache.recompute_links();
        Ok(cache)
    }

    /// (Re)index a single vault-relative path and refresh the link maps. Use
    /// this for one-off invalidations (a save, a watcher event). Bulk callers
    /// should loop [`index_path_no_recompute`](Self::index_path_no_recompute)
    /// and call [`recompute_links`](Self::recompute_links) once at the end.
    pub fn index_path(&mut self, root: &Path, rel: &str) -> Result<(), VaultError> {
        let existed = self.files.contains_key(rel);
        if !self.index_path_no_recompute(root, rel)? {
            return Ok(());
        }
        if existed && self.files.contains_key(rel) {
            // #16: a content edit of an EXISTING file only changes that file's
            // own outgoing links — link resolution depends on the file *set*
            // (paths), not other files' content, which are unchanged here. So
            // recompute just this source instead of the whole vault's link map.
            self.recompute_source(rel);
        } else {
            // A newly-added or deleted file changes the file set, which can flip
            // OTHER files' links between resolved/unresolved — full recompute.
            self.recompute_links();
        }
        Ok(())
    }

    /// Recompute the link maps for a single source (its content changed but the
    /// file set did not). Cheap: O(this file's links) instead of O(all links).
    fn recompute_source(&mut self, source: &str) {
        self.resolved.remove(source);
        self.unresolved.remove(source);
        // Drop this source's contributions to the reverse index; they are
        // re-added below from its (possibly changed) links.
        for hits in self.backlink_index.values_mut() {
            hits.retain(|h| h.source_path != source);
        }
        let Some(hash) = self.files.get(source).map(|f| f.hash.clone()) else {
            self.backlink_index.retain(|_, v| !v.is_empty());
            return;
        };
        let Some(md) = self.meta.get(&hash).cloned() else {
            self.backlink_index.retain(|_, v| !v.is_empty());
            return;
        };
        let file_paths: Vec<String> = self.files.keys().cloned().collect();
        for link in &md.links {
            match resolve_target(&link.link, &file_paths) {
                Some(target) => {
                    self.push_backlink(&target, source, link);
                    *self
                        .resolved
                        .entry(source.to_string())
                        .or_default()
                        .entry(target)
                        .or_insert(0) += 1;
                }
                None => {
                    *self
                        .unresolved
                        .entry(source.to_string())
                        .or_default()
                        .entry(link.link.clone())
                        .or_insert(0) += 1;
                }
            }
        }
        // Sweep orphaned metadata here too (the full recompute isn't run on this
        // path), so an edit's superseded content hash doesn't leak (#2).
        let live: HashSet<String> = self.files.values().map(|f| f.hash.clone()).collect();
        self.meta.retain(|hash, _| live.contains(hash));
        // Drop any reverse-index buckets this source's edit left empty.
        self.backlink_index.retain(|_, v| !v.is_empty());
    }

    /// Record one backlink hit into the reverse index (keyed by the resolved
    /// target path, lowercased for case-insensitive lookup).
    fn push_backlink(&mut self, target: &str, source: &str, link: &LinkRef) {
        self.backlink_index
            .entry(target.to_lowercase())
            .or_default()
            .push(BacklinkHit {
                source_path: source.to_owned(),
                line_no: link.line,
                link_text: link.link.clone(),
                snippet: String::new(),
            });
    }

    /// Core (re)index of one path, WITHOUT recomputing the link maps. Reads the
    /// file, fingerprints it, parses metadata. Returns `true` when the file set
    /// changed (the caller must `recompute_links`), `false` on a no-op
    /// short-circuit (unchanged file, or too large to index).
    fn index_path_no_recompute(&mut self, root: &Path, rel: &str) -> Result<bool, VaultError> {
        let abs = crate::security::resolve_in_vault(root, rel)?;
        // Stat first so an unchanged file short-circuits before the (far more
        // expensive) read + hash + parse. `mtime`+`size` is the standard cheap
        // change-fingerprint; a collision would need a same-size edit within the
        // same filesystem mtime tick, which our own writes never produce (each
        // atomic write bumps mtime). Watcher-driven external edits also move
        // mtime. NotFound => the file was deleted, so drop it.
        let fs_meta = match std::fs::metadata(&abs) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(self.files.remove(rel).is_some());
            }
            Err(e) => return Err(VaultError::Io(e.to_string())),
        };
        let mtime = fs_meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let size = fs_meta.len();
        if let Some(prev) = self.files.get(rel) {
            if prev.mtime == mtime && prev.size == size {
                return Ok(false);
            }
        }
        // Skip files too large for a reasonable markdown note — an
        // accidental 8GB video in the vault shouldn't OOM the app.
        const MAX_METADATA_FILE_SIZE: u64 = 10 * 1024 * 1024; // 10 MB
        if size > MAX_METADATA_FILE_SIZE {
            return Ok(false);
        }

        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(self.files.remove(rel).is_some());
            }
            Err(e) => return Err(VaultError::Io(e.to_string())),
        };

        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        let hash = hex_encode(&hasher.finalize());

        let parsed = parse_one(&content);
        self.meta.insert(hash.clone(), parsed);
        self.files
            .insert(rel.to_owned(), FileMeta { mtime, size, hash });
        Ok(true)
    }

    /// Drop a path from the cache (file deleted).
    pub fn remove_path(&mut self, rel: &str) {
        self.files.remove(rel);
        self.recompute_links();
    }

    /// Re-key a path after a rename (content unchanged, just the path moves).
    ///
    /// Handles both a file rename (exact key) and a folder rename: renaming a
    /// directory moves every `.md` file under it, so re-key every entry whose
    /// key sits under the `from/` prefix onto `to/`. Without the prefix pass a
    /// folder rename left every child keyed under the old path until the next
    /// full-vault reopen.
    pub fn rename_path(&mut self, from: &str, to: &str) {
        // Exact file rename.
        if let Some(meta) = self.files.remove(from) {
            self.files.insert(to.to_owned(), meta);
        }
        // Folder rename: re-key children under the `from/` prefix.
        let prefix = format!("{from}/");
        let moved: Vec<String> = self
            .files
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        for old_key in moved {
            if let Some(meta) = self.files.remove(&old_key) {
                let new_key = format!("{to}/{}", &old_key[prefix.len()..]);
                self.files.insert(new_key, meta);
            }
        }
        self.recompute_links();
    }

    /// Recompute the resolved/unresolved link maps from the parsed metadata.
    ///
    /// Must be called whenever `files`/`meta` change. O(total links).
    fn recompute_links(&mut self) {
        self.resolved.clear();
        self.unresolved.clear();
        self.backlink_index.clear();
        let file_paths: Vec<String> = self.files.keys().cloned().collect();
        for source in &file_paths {
            let hash = &self.files[source].hash;
            let Some(md) = self.meta.get(hash) else {
                continue;
            };
            for link in &md.links {
                match resolve_target(&link.link, &file_paths) {
                    Some(target) => {
                        // `md`/`hash` borrow self.meta/self.files immutably; the
                        // reverse index is a disjoint field, so push into it
                        // directly rather than via `push_backlink` (a `&mut
                        // self` method would conflict with those borrows).
                        self.backlink_index
                            .entry(target.to_lowercase())
                            .or_default()
                            .push(BacklinkHit {
                                source_path: source.clone(),
                                line_no: link.line,
                                link_text: link.link.clone(),
                                snippet: String::new(),
                            });
                        *self
                            .resolved
                            .entry(source.clone())
                            .or_default()
                            .entry(target)
                            .or_insert(0) += 1;
                    }
                    None => {
                        *self
                            .unresolved
                            .entry(source.clone())
                            .or_default()
                            .entry(link.link.clone())
                            .or_insert(0) += 1;
                    }
                }
            }
        }
        // Sweep orphaned metadata: every edit inserts a new hash-keyed entry in
        // `meta`, but `remove_path`/`rename_path` only touch `files`, so old
        // content hashes would accumulate for the whole session. Drop any `meta`
        // entry whose hash is no longer referenced by a live `files` fingerprint.
        let live: HashSet<String> = self.files.values().map(|f| f.hash.clone()).collect();
        self.meta.retain(|hash, _| live.contains(hash));
    }

    /// Backlinks for `target` (a vault-relative path): every other file that
    /// links to it. O(hits) — a lookup into the reverse index built at link
    /// recompute time, not a re-resolution of the whole vault's links. Sorted
    /// (source, line) for stable output.
    pub fn backlinks(&self, target: &str) -> Vec<BacklinkHit> {
        let mut out = self
            .backlink_index
            .get(&target.to_lowercase())
            .cloned()
            .unwrap_or_default();
        out.sort_by(|a, b| {
            a.source_path
                .cmp(&b.source_path)
                .then(a.line_no.cmp(&b.line_no))
        });
        out
    }

    /// Number of files linking to `target`, without cloning the hit list.
    /// Feeds the properties panel's count badge (which discards snippets).
    pub fn backlink_count(&self, target: &str) -> usize {
        self.backlink_index
            .get(&target.to_lowercase())
            .map_or(0, |v| v.len())
    }

    /// Every `(path, tags)` pair for indexed `.md` files, for graph tag-coloring
    /// (§12). Walks `files -> hash -> meta` the same way [`graph_edges`](Self::graph_edges)
    /// walks `resolved`, so the two views of the cache can't drift. Tags come back
    /// verbatim from [`FileMetadata::tags`] — no `#` prefix, case preserved as
    /// written in the note — so the frontend can lowercase for grouping without
    /// losing the original spelling for display. Untagged notes get an empty vec
    /// (not a skip), so the graph's folder-fallback decision sees them.
    ///
    /// O(files), sorted by path for stable output.
    pub fn file_tags(&self) -> Vec<(String, Vec<String>)> {
        let mut out: Vec<(String, Vec<String>)> = self
            .files
            .iter()
            .filter_map(|(path, fm)| {
                self.meta
                    .get(&fm.hash)
                    .map(|md| (path.clone(), md.tags.clone()))
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// All resolved graph edges as `(source, target, weight)` triples, derived
    /// from [`MetadataCache::resolved`]. This is the single source of truth the
    /// graph view reads from instead of re-deriving a link map. `weight` is the
    /// number of times `source` links to `target`.
    ///
    /// Edges are sorted by (source, target) for stable output/order in tests.
    pub fn graph_edges(&self) -> Vec<(String, String, usize)> {
        let mut out: Vec<(String, String, usize)> = Vec::new();
        for (source, targets) in &self.resolved {
            for (target, count) in targets {
                out.push((source.clone(), target.clone(), *count));
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        out
    }
}
