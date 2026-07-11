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
    /// Sources currently carrying a draft overlay (an unsaved buffer whose links
    /// are layered on top of on-disk truth at the backlinks READ path). Tracked
    /// so the merge in [`backlinks`](Self::backlinks) /
    /// [`backlink_count`](Self::backlink_count) can EXCLUDE each overlaid
    /// source's on-disk backlink hits — the unsaved buffer supersedes what's on
    /// disk — and replace them with the draft's own hits in `draft_backlinks`.
    pub draft_overlaid: HashSet<String>,
    /// Draft-overlay backlink hits, keyed by lowercased resolved target (mirrors
    /// `backlink_index` but kept SEPARATE). `overlay_draft` writes ONLY here,
    /// never into `resolved`/`backlink_index`, so the graph view (which reads
    /// solely on-disk truth via [`graph_edges`](Self::graph_edges)) never sees
    /// phantom draft edges (#A). Merged into the backlinks read path on demand.
    pub draft_backlinks: HashMap<String, Vec<BacklinkHit>>,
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
        // Links come from the cached on-disk `meta` (empty when the source has
        // no fingerprint/meta — the derivation still drops its old
        // contributions, matching the previous early-return behavior).
        let links: Vec<LinkRef> = self
            .files
            .get(source)
            .map(|f| f.hash.clone())
            .and_then(|hash| self.meta.get(&hash))
            .map(|md| md.links.clone())
            .unwrap_or_default();
        // `None` content: on-disk recompute leaves snippets empty for
        // `get_backlinks` to fill by reading the source line from disk (#8).
        self.derive_source_links(source, &links);
        // Sweep orphaned metadata here too (the full recompute isn't run on this
        // path), so an edit's superseded content hash doesn't leak (#2).
        let live: HashSet<String> = self.files.values().map(|f| f.hash.clone()).collect();
        self.meta.retain(|hash, _| live.contains(hash));
        // Drop any reverse-index buckets this source's edit left empty.
        self.backlink_index.retain(|_, v| !v.is_empty());
    }

    /// Removal-prelude + resolve/derive for one source's ON-DISK links. Called
    /// by [`recompute_source`](Self::recompute_source) (links from cached meta).
    /// Draft overlays no longer flow through here — they live in a separate
    /// store ([`draft_backlinks`](Self::draft_backlinks)) so the graph view,
    /// which reads only on-disk truth, never sees phantom draft edges (#A).
    ///
    /// Drops `source`'s prior contributions to `resolved`/`unresolved`/
    /// `backlink_index`, then re-derives from `links`. Snippets are left empty;
    /// `get_backlinks` fills them from disk at read time.
    ///
    /// Two passes keep the borrow of `self.files` (used to resolve link targets)
    /// scoped to resolution only (#B): (1) resolve THIS source's links into a
    /// small local Vec — one entry per link of this one source, not the whole
    /// vault; (2) drop that borrow and mutate the derived maps. `resolve_target`
    /// takes `&[String]`, so the path set is materialized once for pass 1 and
    /// released before pass 2 touches `resolved`/`backlink_index`.
    fn derive_source_links(&mut self, source: &str, links: &[LinkRef]) {
        self.resolved.remove(source);
        self.unresolved.remove(source);
        // Drop this source's contributions to the reverse index; they are
        // re-added below from its (possibly changed) links.
        for hits in self.backlink_index.values_mut() {
            hits.retain(|h| h.source_path != source);
        }
        // Pass 1: resolve this source's links against the file set. The path
        // set is borrowed only here, then dropped; only the per-link resolved
        // targets flow into pass 2.
        let resolved_targets: Vec<Option<String>> = {
            // Borrow the file paths (no per-path String clone) only for this
            // resolution pass; the borrow is dropped before pass 2 mutates.
            let file_paths: Vec<&str> = self.files.keys().map(|s| s.as_str()).collect();
            links
                .iter()
                .map(|link| resolve_target(&link.link, &file_paths))
                .collect()
        };
        // Pass 2: mutate the derived maps (no borrow of self.files live).
        for (link, target_opt) in links.iter().zip(resolved_targets) {
            match target_opt {
                Some(target) => {
                    self.push_backlink(&target, source, link, String::new());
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
    }

    /// Overlay unsaved editor content for `source` into a SEPARATE draft store,
    /// so `backlinks()` reflects a `[[wikilink]]` typed into a draft buffer
    /// before it's saved to disk (#9, mirrors Obsidian's `linkUpdaters`
    /// documented in EH-0019 bite 4: live editors contribute backlinks ahead
    /// of their flush to `fileCache`).
    ///
    /// Writes ONLY to `draft_backlinks` (plus marking `draft_overlaid`) — never
    /// to the on-disk `resolved`/`unresolved`/`backlink_index`. This is the #A
    /// fix: previously the overlay mutated the SHARED derived maps, and since
    /// the only reversion path (`clear_draft_overlays`) was wired solely to the
    /// backlinks read, the graph view (`graph_edges`) read those same maps with
    /// no overlay management and served phantom draft edges until the next
    /// backlinks fetch. Now `graph_edges` reads only on-disk truth and is
    /// immune; the backlinks read path merges `draft_backlinks` at read time.
    ///
    /// `source` need not already exist in `files` — an unsaved new file can
    /// still contribute outgoing links. Re-pushing a changed buffer first
    /// strips this source's prior draft hits (no accumulation). Each hit's
    /// snippet is captured from the buffer so `get_backlinks` skips the
    /// (wrong/blank) disk re-read for an overlaid source (#8).
    pub fn overlay_draft(&mut self, source: &str, content: &str) {
        // #5 backstop: the draft maps are bounded only by the frontend calling
        // clear_draft_overlays before each batch. A caller that forgets could
        // grow them unboundedly. 512 is far above any real open-editor count, so
        // refusing new sources past the cap is safe insurance (an existing
        // overlaid source is still allowed to re-push).
        // ponytail: skip-past-cap backstop; per-source LRU only if a real workflow exceeds it.
        const MAX_DRAFT_SOURCES: usize = 512;
        if !self.draft_overlaid.contains(source) && self.draft_overlaid.len() >= MAX_DRAFT_SOURCES {
            use std::sync::atomic::{AtomicBool, Ordering};
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "[metadata] draft overlay cap ({MAX_DRAFT_SOURCES}) reached; \
                     ignoring new source '{source}' (frontend likely skipped clear_draft_overlays)"
                );
            }
            return;
        }
        let parsed = parse_one(content);
        // Drop this source's prior draft hits before re-deriving, so a re-push
        // with a changed buffer replaces rather than accumulates.
        self.clear_draft_source(source);
        let draft_lines: Vec<&str> = content.lines().collect();
        // Resolve the draft's links against the same on-disk file set the graph
        // uses, so a draft `[[Ideas]]` resolves identically to a saved one.
        let file_paths: Vec<&str> = self.files.keys().map(|s| s.as_str()).collect();
        for link in &parsed.links {
            if let Some(target) = resolve_target(&link.link, &file_paths) {
                let snippet = link
                    .line
                    .checked_sub(1)
                    .and_then(|i| draft_lines.get(i))
                    .map(|l| l.trim().to_owned())
                    .unwrap_or_default();
                self.draft_backlinks
                    .entry(target.to_lowercase())
                    .or_default()
                    .push(BacklinkHit {
                        source_path: source.to_owned(),
                        line_no: link.line,
                        link_text: link.link.clone(),
                        snippet,
                    });
            }
        }
        // Always mark overlaid: even a draft with zero resolved links must
        // suppress this source's on-disk backlink hits in the read-time merge
        // (the unsaved buffer is the truth for this source).
        self.draft_overlaid.insert(source.to_owned());
        self.draft_backlinks.retain(|_, v| !v.is_empty());
    }

    /// Strip one source's draft-overlay contributions (used by re-push in
    /// [`overlay_draft`](Self::overlay_draft)). Leaves on-disk maps untouched.
    fn clear_draft_source(&mut self, source: &str) {
        for hits in self.draft_backlinks.values_mut() {
            hits.retain(|h| h.source_path != source);
        }
        self.draft_backlinks.retain(|_, v| !v.is_empty());
        self.draft_overlaid.remove(source);
    }

    /// Clear every draft overlay (#5 overlay-poisoning fix).
    ///
    /// Because overlays now live in a separate store and never mutated the
    /// on-disk maps, clearing is a simple wipe of `draft_overlaid` +
    /// `draft_backlinks` — no per-source rebuild is needed (the on-disk
    /// `resolved`/`backlink_index` were never touched). The frontend calls this
    /// before each backlinks batch and re-pushes only the still-dirty tabs, so
    /// a discarded/closed draft's links vanish on the next read.
    pub fn clear_draft_overlays(&mut self) {
        self.draft_overlaid.clear();
        self.draft_backlinks.clear();
    }

    /// Record one backlink hit into the reverse index (keyed by the resolved
    /// target path, lowercased for case-insensitive lookup). `snippet` is the
    /// captured source-line text (draft overlays fill it, #8); on-disk
    /// recomputes pass an empty string and fill it from disk at read time.
    fn push_backlink(&mut self, target: &str, source: &str, link: &LinkRef, snippet: String) {
        self.backlink_index
            .entry(target.to_lowercase())
            .or_default()
            .push(BacklinkHit {
                source_path: source.to_owned(),
                line_no: link.line,
                link_text: link.link.clone(),
                snippet,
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

    /// Drop a path WITHOUT recomputing links. Bulk callers (a folder delete that
    /// purges many entries) should loop this then call [`recompute_links`] ONCE
    /// afterward, mirroring the `index_path_no_recompute` + single-recompute
    /// pattern in [`build`]. Calling `remove_path` in a loop instead runs the
    /// O(total links) recompute + meta orphan-sweep per deleted file (O(N) full
    /// recomputes for an N-file folder) — correct but wasteful.
    ///
    /// [`recompute_links`]: Self::recompute_links
    /// [`build`]: Self::build
    pub fn remove_path_no_recompute(&mut self, rel: &str) {
        self.files.remove(rel);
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
    pub(crate) fn recompute_links(&mut self) {
        self.resolved.clear();
        self.unresolved.clear();
        self.backlink_index.clear();
        let file_paths: Vec<&str> = self.files.keys().map(|s| s.as_str()).collect();
        for &source in &file_paths {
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
                                source_path: source.to_string(),
                                line_no: link.line,
                                link_text: link.link.clone(),
                                snippet: String::new(),
                            });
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
    ///
    /// Merges any draft-overlay hits ([`overlay_draft`](Self::overlay_draft)) on
    /// top of on-disk truth at READ time: a source carrying an active overlay
    /// has its on-disk hits dropped (the unsaved buffer supersedes disk) and
    /// replaced by its draft hits, so an unsaved `[[wikilink]]` surfaces here
    /// without a disk write (#9) while the on-disk maps stay clean for the
    /// graph view (#A).
    pub fn backlinks(&self, target: &str) -> Vec<BacklinkHit> {
        let key = target.to_lowercase();
        let mut out = self.backlink_index.get(&key).cloned().unwrap_or_default();
        // A draft overlay supersedes a source's on-disk links (the unsaved
        // buffer is the truth for that source): drop on-disk hits from overlaid
        // sources, then layer the draft's own hits on top (#A/#9).
        if !self.draft_overlaid.is_empty() {
            out.retain(|h| !self.draft_overlaid.contains(&h.source_path));
        }
        if let Some(draft) = self.draft_backlinks.get(&key) {
            out.extend(draft.iter().cloned());
        }
        out.sort_by(|a, b| {
            a.source_path
                .cmp(&b.source_path)
                .then(a.line_no.cmp(&b.line_no))
        });
        out
    }

    /// Number of files linking to `target`, without cloning the hit list.
    /// Feeds the properties panel's count badge (which discards snippets).
    /// Mirrors the draft merge in [`backlinks`](Self::backlinks).
    pub fn backlink_count(&self, target: &str) -> usize {
        let key = target.to_lowercase();
        let disk = self.backlink_index.get(&key).map_or(0, |v| {
            if self.draft_overlaid.is_empty() {
                v.len()
            } else {
                v.iter()
                    .filter(|h| !self.draft_overlaid.contains(&h.source_path))
                    .count()
            }
        });
        let draft = self.draft_backlinks.get(&key).map_or(0, Vec::len);
        disk + draft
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal disk-free cache with one real indexed file so `[[Ideas]]`
    /// resolves to `Ideas.md`. No content is read; the file just has to appear
    /// in `files` for `resolve_target` to see it.
    fn cache_with_ideas() -> MetadataCache {
        let mut c = MetadataCache::default();
        c.files.insert(
            "Ideas.md".to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: "h".to_string(),
            },
        );
        c.meta.insert("h".to_string(), FileMetadata::default());
        c
    }

    #[test]
    fn clear_draft_overlays_evicts_phantom_link_from_never_saved_source() {
        let mut c = cache_with_ideas();
        // A never-saved buffer links to Ideas; overlay records it (#5).
        c.overlay_draft("Draft.md", "linking to [[Ideas]]\n");
        assert!(
            c.backlinks("Ideas.md")
                .iter()
                .any(|b| b.source_path == "Draft.md"),
            "overlay should surface the draft backlink"
        );
        assert!(c.draft_overlaid.contains("Draft.md"));

        // Discarding the draft without saving, then clearing, must evict the
        // phantom link rather than letting it poison Ideas.md all session.
        c.clear_draft_overlays();
        assert!(
            !c.backlinks("Ideas.md")
                .iter()
                .any(|b| b.source_path == "Draft.md"),
            "clear_draft_overlays must remove the never-saved source's phantom link"
        );
        assert!(
            c.draft_overlaid.is_empty(),
            "clear_draft_overlays must empty the overlaid-source set"
        );
    }

    #[test]
    fn overlay_draft_caps_distinct_sources() {
        // #5: a frontend that never calls clear_draft_overlays must not grow the
        // draft maps unboundedly. Past the cap, new sources are ignored.
        let mut c = cache_with_ideas();
        for i in 0..1000 {
            c.overlay_draft(&format!("Draft{i}.md"), "linking to [[Ideas]]\n");
        }
        assert!(
            c.draft_overlaid.len() <= 512,
            "draft_overlaid must be capped, got {}",
            c.draft_overlaid.len()
        );
    }

    #[test]
    fn bulk_remove_no_recompute_then_one_recompute_sweeps_meta_and_backlinks() {
        // F4: a folder delete purges many entries via remove_path_no_recompute
        // then ONE recompute_links. Assert the deleted files' meta hashes are
        // swept (no orphan leak) and their backlink edges are gone.
        let mut c = MetadataCache::default();
        // folder/a.md links [[folder/b.md]]; both live under folder/.
        c.files.insert(
            "folder/a.md".to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: "ha".to_string(),
            },
        );
        c.files.insert(
            "folder/b.md".to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: "hb".to_string(),
            },
        );
        c.meta.insert(
            "ha".to_string(),
            FileMetadata {
                links: vec![LinkRef {
                    link: "folder/b.md".to_string(),
                    display: "b".to_string(),
                    line: 1,
                }],
                ..Default::default()
            },
        );
        c.meta.insert("hb".to_string(), FileMetadata::default());
        c.recompute_links();
        assert!(
            c.backlinks("folder/b.md")
                .iter()
                .any(|b| b.source_path == "folder/a.md"),
            "precondition: a.md should back-link b.md"
        );

        // Purge the folder the way delete_entry does: no per-file recompute,
        // one recompute at the end.
        for p in ["folder/a.md", "folder/b.md"] {
            c.remove_path_no_recompute(p);
        }
        c.recompute_links();

        assert!(c.files.is_empty(), "files must be empty after purge");
        assert!(
            c.meta.is_empty(),
            "recompute_links must sweep orphaned meta hashes, got {:?}",
            c.meta.keys().collect::<Vec<_>>()
        );
        assert!(
            c.backlinks("folder/b.md").is_empty(),
            "deleted source's backlink edge must be gone"
        );
    }

    #[test]
    fn overlay_draft_captures_snippet_from_buffer() {
        let mut c = cache_with_ideas();
        // The link sits on line 2; its snippet must be that buffer line's text
        // (#8), not a disk read at line 2 of a file that doesn't exist.
        c.overlay_draft("Draft.md", "first line\nlinking to [[Ideas]] here\n");
        let bl = c.backlinks("Ideas.md");
        let hit = bl
            .iter()
            .find(|b| b.source_path == "Draft.md")
            .expect("draft backlink present");
        assert_eq!(hit.snippet, "linking to [[Ideas]] here");
    }

    #[test]
    fn graph_edges_exclude_draft_only_links() {
        // #A: a draft-only [[wikilink]] must surface in backlinks (EH-0012) but
        // NEVER in graph_edges, which reads only on-disk truth. Previously the
        // overlay mutated the shared resolved map, leaving a phantom graph edge.
        let mut c = cache_with_ideas();
        // No on-disk links exist yet, so the graph is empty.
        assert!(c.graph_edges().is_empty());
        c.overlay_draft("Draft.md", "linking to [[Ideas]]\n");
        // Backlinks read path still merges the draft (EH-0012 preserved)...
        assert!(
            c.backlinks("Ideas.md")
                .iter()
                .any(|b| b.source_path == "Draft.md"),
            "backlinks must still surface the unsaved draft link"
        );
        // ...but the graph must not see the draft-only edge.
        let edges = c.graph_edges();
        assert!(
            !edges
                .iter()
                .any(|(s, t, _)| s == "Draft.md" && t == "Ideas.md"),
            "graph_edges must not include draft-only edges; got {edges:?}"
        );
        assert!(
            edges.is_empty(),
            "no on-disk edges exist, so graph must stay empty; got {edges:?}"
        );
    }

    #[test]
    fn draft_overlay_supersedes_on_disk_in_backlinks_not_graph() {
        // #A: an unsaved buffer that DROPS a link must hide the source's
        // on-disk backlink (the buffer is the truth for that source) while the
        // graph still shows the on-disk edge (drafts never touch on-disk truth).
        let mut c = MetadataCache::default();
        c.files.insert(
            "Note.md".to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: "h1".to_string(),
            },
        );
        c.files.insert(
            "Ideas.md".to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: "h2".to_string(),
            },
        );
        c.meta.insert(
            "h1".to_string(),
            FileMetadata {
                links: vec![LinkRef {
                    link: "Ideas".to_string(),
                    display: "Ideas".to_string(),
                    line: 1,
                }],
                ..Default::default()
            },
        );
        c.meta.insert("h2".to_string(), FileMetadata::default());
        c.recompute_links();
        // On-disk: Note.md -> Ideas.md.
        assert!(c
            .graph_edges()
            .iter()
            .any(|(s, t, _)| s == "Note.md" && t == "Ideas.md"));
        assert!(c
            .backlinks("Ideas.md")
            .iter()
            .any(|b| b.source_path == "Note.md"));
        // Draft buffer for Note.md drops the link.
        c.overlay_draft("Note.md", "no links anymore");
        // Backlinks: draft hides Note.md's on-disk hit.
        assert!(
            !c.backlinks("Ideas.md")
                .iter()
                .any(|b| b.source_path == "Note.md"),
            "draft without the link must suppress Note.md's on-disk backlink"
        );
        // Graph: on-disk edge is untouched by the draft.
        assert!(
            c.graph_edges()
                .iter()
                .any(|(s, t, _)| s == "Note.md" && t == "Ideas.md"),
            "graph must keep the on-disk edge despite the draft"
        );
        // Clearing overlays restores the on-disk backlink.
        c.clear_draft_overlays();
        assert!(c
            .backlinks("Ideas.md")
            .iter()
            .any(|b| b.source_path == "Note.md"));
    }
}
