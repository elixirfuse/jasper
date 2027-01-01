use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::Path;

use super::types::{BacklinkHit, FileMeta, LinkRef, MetadataCache};
use crate::fsio::{collect_indexable_files, VaultError};
use crate::metadata::parser::{hex_encode, parse_one};
use crate::metadata::resolver::LinkIndex;

impl MetadataCache {
    /// Build a fresh cache by walking every `.md` file under `root`.
    ///
    /// Indexes every file WITHOUT recomputing the link maps per file, then
    /// recomputes once at the end — O(N + total_links) instead of the old
    /// O(N × total_links) (a full link-map rebuild after each of N files).
    pub fn build(root: &Path) -> Result<Self, VaultError> {
        let mut cache = Self::default();
        for abs in collect_indexable_files(root) {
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

    /// Fingerprint of the content last indexed for `rel`, if any.
    pub fn content_hash(&self, rel: &str) -> Option<&str> {
        self.files.get(rel).map(|f| f.hash.as_str())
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
            let index = LinkIndex::new(&file_paths);
            links
                .iter()
                .map(|link| link.resolve(&index, source))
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
    pub fn index_path_no_recompute(&mut self, root: &Path, rel: &str) -> Result<bool, VaultError> {
        let abs = crate::security::resolve_in_vault(root, rel)?;
        // Stat first so an unchanged file short-circuits before the (far more
        // expensive) read + hash + parse. `mtime`+`size` is the standard cheap
        // change-fingerprint; a collision would need a same-size edit within the
        // same filesystem mtime tick, which our own writes never produce (each
        // atomic write bumps mtime). Watcher-driven external edits also move
        // mtime. NotFound => the file was deleted, so drop it.
        let fs_meta = match std::fs::metadata(&abs) {
            Ok(m) if m.is_file() => m,
            Ok(_) => {
                return Ok(self.files.remove(rel).is_some());
            }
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
        let ctime = fs_meta
            .created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(mtime);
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

        let content = match jasper_core::vault_io::read_regular_string_capped(
            &abs,
            MAX_METADATA_FILE_SIZE,
            "metadata",
        ) {
            Ok(c) => c,
            Err(VaultError::NotFound) | Err(VaultError::InvalidPath(_)) => {
                return Ok(self.files.remove(rel).is_some());
            }
            Err(e) => return Err(e),
        };

        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        let hash = hex_encode(&hasher.finalize());

        let parsed = if rel.to_ascii_lowercase().ends_with(".canvas") {
            crate::metadata::parser::parse_canvas(&content)
        } else {
            parse_one(&content)
        };
        self.meta.insert(hash.clone(), parsed);
        self.files.insert(
            rel.to_owned(),
            FileMeta {
                mtime,
                ctime,
                size,
                hash,
            },
        );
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
        self.rekey(from, to);
        self.recompute_links();
    }

    /// [`rename_path`](Self::rename_path) for a rename that has landed on disk.
    /// A file with a new extension may have become a note, or stopped being one.
    pub fn rename_on_disk(&mut self, root: &Path, from: &str, to: &str) {
        self.rekey(from, to);
        let ext = |rel: &str| Path::new(rel).extension().map(|e| e.to_ascii_lowercase());
        let new_ext = ext(to);
        if new_ext != ext(from) && root.join(to).is_file() {
            // Dropped first: with its size and time unchanged, the entry would
            // pass for up to date with what was parsed as the old type.
            self.files.remove(to);
            if new_ext.is_some_and(|e| e == "md" || e == "canvas") {
                if let Err(e) = self.index_path_no_recompute(root, to) {
                    eprintln!("[metadata] index of renamed {to} failed: {e:?}");
                }
            }
        }
        self.recompute_links();
    }

    fn rekey(&mut self, from: &str, to: &str) {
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
    }

    /// Recompute the resolved/unresolved link maps from the parsed metadata.
    ///
    /// Must be called whenever `files`/`meta` change. O(total links).
    pub(crate) fn recompute_links(&mut self) {
        self.resolved.clear();
        self.unresolved.clear();
        self.backlink_index.clear();
        let file_paths: Vec<&str> = self.files.keys().map(|s| s.as_str()).collect();
        // Normalize every path once for the whole pass (see `LinkIndex`).
        let index = LinkIndex::new(&file_paths);
        for &source in &file_paths {
            let hash = &self.files[source].hash;
            let Some(md) = self.meta.get(hash) else {
                continue;
            };
            for link in &md.links {
                match link.resolve(&index, source) {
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
}
