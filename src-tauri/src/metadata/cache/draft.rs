use super::types::{BacklinkHit, MetadataCache};
use crate::metadata::parser::parse_one;
use crate::metadata::resolver::LinkIndex;

impl MetadataCache {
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
        let index = LinkIndex::new(&file_paths);
        for link in &parsed.links {
            if let Some(target) = link.resolve(&index, source) {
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
    pub fn clear_draft_source(&mut self, source: &str) {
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
}
