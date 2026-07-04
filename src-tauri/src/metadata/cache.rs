use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::parser::{hex_encode, parse_one};
use super::resolver::resolve_target;
use crate::fsio::VaultError;
use crate::search::collect_md_files;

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
}

impl MetadataCache {
    /// Build a fresh cache by walking every `.md` file under `root`.
    pub fn build(root: &Path) -> Result<Self, VaultError> {
        let mut cache = Self::default();
        for abs in collect_md_files(root) {
            let rel = abs
                .strip_prefix(root)
                .map_err(|_| VaultError::OutsideVault)?
                .to_string_lossy()
                .replace('\\', "/");
            cache.index_path(root, &rel)?;
        }
        cache.recompute_links();
        Ok(cache)
    }

    /// (Re)index a single vault-relative path. Reads the file, fingerprints
    /// it, parses metadata. Called by [`build`](Self::build) and on
    /// invalidation.
    pub fn index_path(&mut self, root: &Path, rel: &str) -> Result<(), VaultError> {
        let abs = crate::security::resolve_in_vault(root, rel)?;
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.remove_path(rel);
                return Ok(());
            }
            Err(e) => return Err(VaultError::Io(e.to_string())),
        };
        let meta = std::fs::metadata(&abs)
            .map_err(|e| VaultError::Io(e.to_string()))?
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let size = content.len() as u64;

        let mut hasher = Sha256::new();
        hasher.update(content.as_bytes());
        let hash = hex_encode(&hasher.finalize());

        let parsed = parse_one(&content);
        self.meta.insert(hash.clone(), parsed);
        self.files.insert(
            rel.to_owned(),
            FileMeta {
                mtime: meta,
                size,
                hash,
            },
        );
        // Content changed -> link maps must be rebuilt for this file's new refs.
        self.recompute_links();
        Ok(())
    }

    /// Drop a path from the cache (file deleted).
    pub fn remove_path(&mut self, rel: &str) {
        self.files.remove(rel);
        self.recompute_links();
    }

    /// Re-key a path after a rename (content unchanged, just the path moves).
    pub fn rename_path(&mut self, from: &str, to: &str) {
        if let Some(meta) = self.files.remove(from) {
            self.files.insert(to.to_owned(), meta);
        }
        self.recompute_links();
    }

    /// Recompute the resolved/unresolved link maps from the parsed metadata.
    ///
    /// Must be called whenever `files`/`meta` change. O(total links).
    fn recompute_links(&mut self) {
        self.resolved.clear();
        self.unresolved.clear();
        let file_paths: Vec<String> = self.files.keys().cloned().collect();
        for source in &file_paths {
            let hash = &self.files[source].hash;
            let Some(md) = self.meta.get(hash) else {
                continue;
            };
            for link in &md.links {
                match resolve_target(&link.link, &file_paths) {
                    Some(target) => {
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
    }

    /// Backlinks for `target` (a vault-relative path): every other file that
    /// links to it. O(total links), matching Obsidian's on-demand scan.
    pub fn backlinks(&self, target: &str) -> Vec<BacklinkHit> {
        let target_norm = target.to_lowercase();
        let mut out = Vec::new();
        for (source, file_meta) in &self.files {
            let Some(md) = self.meta.get(&file_meta.hash) else {
                continue;
            };
            for link in &md.links {
                // A link counts as a backlink if its target resolves to `target`.
                // We don't have the full path list cheaply here, so compare the
                // link's resolved form via the resolved map when present;
                // otherwise resolve against the known file set.
                let linked_to = self.resolved.get(source).and_then(|m| {
                    m.iter()
                        .find(|(t, _)| t.to_lowercase() == target_norm)
                        .map(|(t, _)| t.clone())
                });
                if let Some(t) = linked_to {
                    if t.to_lowercase() == target_norm {
                        out.push(BacklinkHit {
                            source_path: source.clone(),
                            line_no: link.line,
                            link_text: link.link.clone(),
                            snippet: String::new(),
                        });
                    }
                }
            }
        }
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
