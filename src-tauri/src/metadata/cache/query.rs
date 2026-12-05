use super::types::{BacklinkHit, MetadataCache};

impl MetadataCache {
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

    /// Vault-wide frontmatter property keys with the number of files using
    /// each, for the global Properties sidebar view. Sorted by key
    /// (case-insensitive) for stable output.
    pub fn property_counts(&self) -> Vec<(String, usize)> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for fm in self.files.values() {
            if let Some(fmap) = self.meta.get(&fm.hash).and_then(|m| m.frontmatter.as_ref()) {
                for k in fmap.keys() {
                    *counts.entry(k.clone()).or_insert(0) += 1;
                }
            }
        }
        let mut out: Vec<(String, usize)> = counts.into_iter().collect();
        out.sort_by(|a, b| {
            a.0.to_lowercase()
                .cmp(&b.0.to_lowercase())
                .then(a.0.cmp(&b.0))
        });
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
