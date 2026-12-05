use super::types::{FileMeta, FileMetadata, LinkRef, MetadataCache};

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

#[test]
fn property_counts_counts_files_per_key() {
    let mut c = MetadataCache::default();
    let fm = |pairs: &[(&str, &str)]| {
        Some(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
    };
    for (path, hash, front) in [
        ("a.md", "ha", fm(&[("status", "x"), ("Tags", "y")])),
        ("b.md", "hb", fm(&[("status", "z")])),
        ("c.md", "hc", None),
    ] {
        c.files.insert(
            path.to_string(),
            FileMeta {
                mtime: 0,
                size: 0,
                hash: hash.to_string(),
            },
        );
        c.meta.insert(
            hash.to_string(),
            FileMetadata {
                frontmatter: front,
                ..FileMetadata::default()
            },
        );
    }
    assert_eq!(
        c.property_counts(),
        vec![("status".to_string(), 2), ("Tags".to_string(), 1)]
    );
}
