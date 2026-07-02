//! Content-hash metadata cache (EH-0019).
//!
//! Per-file metadata (links, tags, frontmatter) keyed by content hash, plus
//! resolved/unresolved link maps and on-demand backlink derivation. This is
//! the keystone subsystem: it lets rename rewrite `[[wikilinks]]`, makes
//! backlinks real, and will later feed the graph and bases cards.
//!
//! All of this is pure, unit-testable, and free of the Tauri runtime. The
//! [`crate`] shell wires it into commands.

use std::collections::HashMap;
use std::path::Path;

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::fsio::{atomic_write, VaultError};
use crate::parse::extract as extract_meta;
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

/// Result of a [`rewrite_links`] pass.
#[derive(Debug, Clone, PartialEq)]
pub struct RewriteReport {
    /// Number of `[[wikilinks]]` rewritten across the vault.
    pub links_touched: usize,
}

/// Errors from the rewrite pass (currently only IO, surfaced via [`VaultError`]).
#[derive(Debug)]
pub enum RewriteError {
    Io(String),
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

/// A single backlink hit returned to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BacklinkHit {
    pub source_path: String,
    pub line_no: usize,
    pub link_text: String,
    pub snippet: String,
}

/// Resolve a raw `[[wikilink]]` target to a vault-relative path.
///
/// Strips `#heading`, `^block`, and `|alias` suffixes, then does a
/// case-insensitive stem match against the file list (first match wins). This
/// is the single source of truth shared by `render_markdown` and the cache's
/// link maps so the two always agree.
pub fn resolve_target(raw_target: &str, file_paths: &[String]) -> Option<String> {
    let stripped = strip_link_suffix(raw_target);
    let target_lower = stripped.to_lowercase();

    // Exact rel-path match first (e.g. [[Notes/Welcome]]).
    if let Some(exact) = file_paths.iter().find(|p| p.to_lowercase() == target_lower) {
        return Some(exact.clone());
    }
    // Stem match: "Welcome" resolves to "Notes/Welcome.md".
    file_paths
        .iter()
        .find(|rel_path| {
            let stem = Path::new(rel_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            stem.to_lowercase() == target_lower
        })
        .cloned()
}

/// Strip `#heading`, `^block`, and `|alias` suffixes from a wikilink target.
fn strip_link_suffix(raw: &str) -> &str {
    let raw = raw.trim();
    // Alias: [[Target|Alias]].
    let raw = raw.split('|').next().unwrap_or(raw).trim();
    // Heading/block: [[Target#heading]] or [[Target^block]].
    let raw = raw.split_once('#').map(|(t, _)| t).unwrap_or(raw).trim();
    let raw = raw.split_once('^').map(|(t, _)| t).unwrap_or(raw).trim();
    raw
}

/// Parse a single file's content into [`FileMetadata`].
fn parse_one(content: &str) -> FileMetadata {
    let doc = extract_meta(content);
    let frontmatter = crate::search::extract_frontmatter(content);

    // Build link refs with line numbers by re-scanning line-by-line for `[[`.
    let mut links = Vec::new();
    let mut in_inline_code = false;
    let mut in_fenced = false;
    for (idx, line) in content.lines().enumerate() {
        let bytes = line.as_bytes();
        let mut j = 0;
        while j < bytes.len() {
            // Fenced toggle.
            if !in_inline_code
                && j + 2 < bytes.len()
                && ((bytes[j] == b'`' && bytes[j + 1] == b'`' && bytes[j + 2] == b'`')
                    || (bytes[j] == b'~' && bytes[j + 1] == b'~' && bytes[j + 2] == b'~'))
            {
                in_fenced = !in_fenced;
                j += 3;
                continue;
            }
            if in_fenced {
                j += 1;
                continue;
            }
            if bytes[j] == b'`' {
                in_inline_code = !in_inline_code;
                j += 1;
                continue;
            }
            if in_inline_code {
                j += 1;
                continue;
            }
            if j + 1 < bytes.len() && bytes[j] == b'[' && bytes[j + 1] == b'[' {
                let start = j + 2;
                if let Some(rel) = line[start..].find("]]") {
                    let inner = &line[start..start + rel];
                    let (target, alias) = if let Some(pipe) = inner.find('|') {
                        (&inner[..pipe], &inner[pipe + 1..])
                    } else {
                        (inner, inner)
                    };
                    let target = target.trim();
                    if !target.is_empty() {
                        links.push(LinkRef {
                            link: target.to_owned(),
                            display: alias.trim().to_owned(),
                            line: idx + 1,
                        });
                    }
                    j = start + rel + 2;
                    continue;
                }
            }
            j += 1;
        }
        // Reset inline-code at each line boundary (a stray backtick can't span lines).
        in_inline_code = false;
    }

    FileMetadata {
        links,
        tags: doc.tags,
        frontmatter,
    }
}

/// Rewrite `[[old]]`-style wikilinks across the vault after a rename.
///
/// For every `.md` file that references the renamed file's stem, replace
/// `[[Old…]]` (and `[[Old|alias]]`, `[[Old#heading]]`) with the new stem, then
/// atomic-write. Returns the count of links touched. Skips code spans/fences,
/// matching [`extract`](crate::parse::extract).
pub fn rewrite_links(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
) -> Result<RewriteReport, RewriteError> {
    let old_stem = Path::new(old_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let new_stem = Path::new(new_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if old_stem.is_empty() {
        return Ok(RewriteReport { links_touched: 0 });
    }

    let mut links_touched = 0usize;
    for abs in collect_md_files(root) {
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let (rewritten, count) = rewrite_text(&content, old_stem, new_stem);
        if count == 0 {
            continue;
        }
        links_touched += count;
        if let Err(e) = atomic_write(&abs, &rewritten) {
            return Err(RewriteError::Io(e.to_string()));
        }
    }
    Ok(RewriteReport { links_touched })
}

/// Rewrite `[[old…]]` → `[[new…]]` in `text`, preserving aliases/headings/blocks.
/// Skips fenced and inline code. Returns the new text and the count touched.
pub(crate) fn rewrite_text(text: &str, old_stem: &str, new_stem: &str) -> (String, usize) {
    let old_lower = old_stem.to_lowercase();
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut count = 0;
    let mut in_inline_code = false;
    let mut in_fenced = false;

    while i < bytes.len() {
        // Fenced code blocks.
        if !in_inline_code
            && i + 2 < bytes.len()
            && ((bytes[i] == b'`' && bytes[i + 1] == b'`' && bytes[i + 2] == b'`')
                || (bytes[i] == b'~' && bytes[i + 1] == b'~' && bytes[i + 2] == b'~'))
        {
            in_fenced = !in_fenced;
            out.push(bytes[i] as char);
            out.push(bytes[i + 1] as char);
            out.push(bytes[i + 2] as char);
            i += 3;
            continue;
        }
        if in_fenced {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        if bytes[i] == b'`' {
            in_inline_code = !in_inline_code;
            out.push('`');
            i += 1;
            continue;
        }
        if in_inline_code {
            out.push(bytes[i] as char);
            i += 1;
            continue;
        }
        // [[wikilink]] detection.
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            if let Some(rel) = text[start..].find("]]") {
                let inner = &text[start..start + rel];
                let (target, rest) = if let Some(pipe) = inner.find('|') {
                    (&inner[..pipe], &inner[pipe..])
                } else {
                    (inner, "")
                };
                // Split the bare stem from #heading/^block suffix. `strip_link_suffix`
                // handles both delimiters correctly (a naive chained split_once
                // loses the intermediate result).
                let bare = strip_link_suffix(target);
                if bare.eq_ignore_ascii_case(&old_lower) {
                    // Rebuild [[<new_stem><suffix><rest>]], preserving heading/block/alias.
                    let suffix = &target[bare.len()..];
                    out.push_str("[[");
                    out.push_str(new_stem);
                    out.push_str(suffix);
                    out.push_str(rest);
                    out.push_str("]]");
                    count += 1;
                } else {
                    out.push_str("[[");
                    out.push_str(inner);
                    out.push_str("]]");
                }
                i = start + rel + 2;
                continue;
            }
        }
        out.push(bytes[i] as char);
        i += 1;
    }

    (out, count)
}

/// Return the vault-relative paths of files that reference `old_stem` or
/// `new_stem` (used to suppress watcher echoes after a rename rewrite). Best
/// effort: reuses [`rewrite_text`] to count without writing.
pub(crate) fn files_referencing(
    root: &Path,
    old_rel: &str,
    new_rel: &str,
) -> Result<Vec<String>, VaultError> {
    let old_stem = Path::new(old_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let new_stem = Path::new(new_rel)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut out = Vec::new();
    for abs in collect_md_files(root) {
        let content = match std::fs::read_to_string(&abs) {
            Ok(c) => c,
            Err(_) => continue,
        };
        let (_, c1) = rewrite_text(&content, old_stem, new_stem);
        if c1 > 0 {
            if let Ok(rel) = abs.strip_prefix(root) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    Ok(out)
}

/// Lowercase hex encode of a byte slice (avoid pulling in the `hex` crate).
fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> std::path::PathBuf {
        use std::fs;
        let dir = std::env::temp_dir().join(format!(
            "jasper_meta_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("Notes")).unwrap();
        fs::write(
            dir.join("Notes/Welcome.md"),
            "# Welcome\n\nLinks to [[Ideas]] and [[Other|alias]].\n",
        )
        .unwrap();
        fs::write(dir.join("Ideas.md"), "Just ideas #tag1 #tag2").unwrap();
        fs::write(dir.join("root.md"), "root links [[Welcome]]").unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn build_indexes_files_and_links() {
        let root = fixture();
        let cache = MetadataCache::build(&root).unwrap();
        assert!(cache.files.contains_key("Notes/Welcome.md"));
        assert!(cache.files.contains_key("Ideas.md"));
        // Welcome -> Ideas resolves; Other is unresolved.
        let resolved_welcome = cache.resolved.get("Notes/Welcome.md").unwrap();
        assert!(resolved_welcome.contains_key("Ideas.md"));
        let unresolved_welcome = cache.unresolved.get("Notes/Welcome.md").unwrap();
        assert!(unresolved_welcome.contains_key("Other"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn backlinks_for_target() {
        let root = fixture();
        let cache = MetadataCache::build(&root).unwrap();
        let bl = cache.backlinks("Ideas.md");
        assert!(
            bl.iter().any(|b| b.source_path == "Notes/Welcome.md"),
            "Welcome should backlink Ideas; got {:?}",
            bl
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_target_strips_suffix() {
        let files = vec!["Notes/Welcome.md".to_string()];
        assert_eq!(
            resolve_target("Welcome", &files),
            Some("Notes/Welcome.md".to_string())
        );
        assert_eq!(
            resolve_target("welcome#Heading", &files),
            Some("Notes/Welcome.md".to_string())
        );
        assert_eq!(
            resolve_target("Welcome|My Alias", &files),
            Some("Notes/Welcome.md".to_string())
        );
        assert_eq!(resolve_target("Missing", &files), None);
    }

    #[test]
    fn rewrite_text_updates_alias_and_heading() {
        let text = "see [[Old]] and [[Old|alias]] and [[Old#sec]]";
        let (out, count) = rewrite_text(text, "Old", "New");
        assert_eq!(count, 3);
        assert!(out.contains("[[New]]"), "{out}");
        assert!(out.contains("[[New|alias]]"), "{out}");
        assert!(out.contains("[[New#sec]]"), "{out}");
    }

    #[test]
    fn rewrite_text_skips_code_spans() {
        let text = "real [[Old]]\n\ncode: `[[Old]]` and:\n\n```\n[[Old]]\n```\n";
        let (out, count) = rewrite_text(text, "Old", "New");
        assert_eq!(count, 1, "only the real link should rewrite; got {out}");
        assert!(out.starts_with("real [[New]]"));
        assert!(out.contains("`[[Old]]`"));
        assert!(out.contains("```\n[[Old]]\n```"));
    }

    #[test]
    fn rewrite_links_rewrites_on_disk() {
        let root = fixture();
        let report = rewrite_links(&root, "Ideas.md", "Concepts.md").unwrap();
        assert_eq!(report.links_touched, 1);
        let content = std::fs::read_to_string(root.join("Notes/Welcome.md")).unwrap();
        assert!(content.contains("[[Concepts]]"), "{content}");
        assert!(!content.contains("[[Ideas]]"), "{content}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn graph_edges_flatten_resolved_map() {
        let root = fixture();
        let cache = MetadataCache::build(&root).unwrap();
        let edges = cache.graph_edges();
        // Welcome -> Ideas, root -> Welcome. Each appears exactly once with
        // weight 1, sorted by (source, target) for stable ordering.
        assert!(
            edges.contains(&("Notes/Welcome.md".to_string(), "Ideas.md".to_string(), 1)),
            "Welcome->Ideas edge missing; got {edges:?}"
        );
        assert!(
            edges.contains(&("root.md".to_string(), "Notes/Welcome.md".to_string(), 1)),
            "root->Welcome edge missing; got {edges:?}"
        );
        // Unresolved links (Welcome -> Other) must NOT appear in resolved edges.
        assert!(
            !edges.iter().any(|(_, t, _)| t == "Other"),
            "unresolved link leaked into graph edges; got {edges:?}"
        );
        // Sorted invariant.
        let mut sorted = edges.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        assert_eq!(edges, sorted, "graph_edges should be sorted");
        std::fs::remove_dir_all(&root).ok();
    }
}
