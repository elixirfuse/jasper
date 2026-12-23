// Metadata cache integration tests: verify the content-hash metadata cache,
// link resolution, backlinks, and `[[wikilink]]` rewriting over a real on-disk
// fixture vault. Covers EH-0019 (metadata cache) and the rename link-rewrite.
//
// Acceptance coverage:
//   - build() indexes files and resolves links
//   - unresolved links land in the unresolved map
//   - backlinks() returns the inverse references
//   - rewrite_links() rewrites [[old]] -> [[new]] across the vault on disk
//   - invalidate / rename_path keep the cache consistent
//   - graph_edges() flattens the resolved map (cache as single source of truth
//     for the graph view, EH-0018)
//   - frontmatter is parsed and exposed on FileMetadata (properties panel)

mod common;

use jasper_lib::metadata::{rewrite_links, MetadataCache};

/// Extended fixture with a link cycle and an unresolved target.
///
/// ```text
/// <tempdir>/
///   root.md           "root links [[Welcome]] and [[Missing]]"
///   Notes/
///     Welcome.md      "# Welcome\n\nSee [[Ideas]] too."
///   Ideas.md          "# Ideas"
/// ```
fn build_linked_vault() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::TempDir::new().expect("create temp vault dir");
    let root = dir.path();

    std::fs::write(
        root.join("root.md"),
        "root links [[Welcome]] and [[Missing]]",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("Notes")).unwrap();
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "# Welcome\n\nSee [[Ideas]] too.",
    )
    .unwrap();
    std::fs::write(root.join("Ideas.md"), "# Ideas").unwrap();

    let canonical = root.canonicalize().expect("canonicalize vault root");
    (dir, canonical)
}

#[test]
fn build_resolves_links_and_tracks_unresolved() {
    let (_guard, root) = build_linked_vault();
    let cache = MetadataCache::build(&root).unwrap();

    // root.md -> Notes/Welcome.md (resolved) and Missing (unresolved).
    let resolved_root = cache.resolved.get("root.md").expect("root.md indexed");
    assert!(
        resolved_root.contains_key("Notes/Welcome.md"),
        "root.md should resolve [[Welcome]]; got {:?}",
        resolved_root
    );
    let unresolved_root = cache
        .unresolved
        .get("root.md")
        .expect("root.md has an unresolved link");
    assert!(
        unresolved_root.contains_key("Missing"),
        "root.md should track [[Missing]] as unresolved; got {:?}",
        unresolved_root
    );
}

#[test]
fn backlinks_returns_inverse_references() {
    let (_guard, root) = build_linked_vault();
    let cache = MetadataCache::build(&root).unwrap();

    // Notes/Welcome.md is linked from root.md.
    let bl = cache.backlinks("Notes/Welcome.md");
    assert!(
        bl.iter().any(|b| b.source_path == "root.md"),
        "root.md should backlink Notes/Welcome.md; got {:?}",
        bl
    );
    // Ideas.md is linked from Notes/Welcome.md.
    let bl_ideas = cache.backlinks("Ideas.md");
    assert!(
        bl_ideas.iter().any(|b| b.source_path == "Notes/Welcome.md"),
        "Welcome should backlink Ideas; got {:?}",
        bl_ideas
    );
}

#[test]
fn rewrite_links_updates_referencing_files_on_disk() {
    let (_guard, root) = build_linked_vault();
    let report = rewrite_links(&root, "Notes/Welcome.md", "Notes/Welcome2.md").unwrap();
    assert_eq!(
        report.links_touched, 1,
        "root.md's [[Welcome]] should be rewritten"
    );
    let root_content = std::fs::read_to_string(root.join("root.md")).unwrap();
    assert!(
        root_content.contains("[[Welcome2]]"),
        "root.md should now link to [[Welcome2]]; got: {root_content}"
    );
    assert!(
        !root_content.contains("[[Welcome]]"),
        "old [[Welcome]] should be gone; got: {root_content}"
    );
}

#[test]
fn invalidate_then_reindex_keeps_cache_consistent() {
    let (_guard, root) = build_linked_vault();
    let mut cache = MetadataCache::build(&root).unwrap();
    // Sanity: before the edit, Welcome links to Ideas.
    assert!(
        cache
            .resolved
            .get("Notes/Welcome.md")
            .map(|m| m.contains_key("Ideas.md"))
            .unwrap_or(false),
        "precondition: Welcome should link to Ideas"
    );

    // Simulate a file edit: reindex Notes/Welcome.md with a new, unresolved link.
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "# Welcome\n\nNow links [[New Target]].",
    )
    .unwrap();
    cache.index_path(&root, "Notes/Welcome.md").unwrap();

    // The old resolved link to Ideas must be gone (recompute rebuilt the maps).
    let still_has_ideas = cache
        .resolved
        .get("Notes/Welcome.md")
        .map(|m| m.contains_key("Ideas.md"))
        .unwrap_or(false);
    assert!(
        !still_has_ideas,
        "old [[Ideas]] link should be gone after reindex"
    );
    // New target is unresolved (no such file).
    let unresolved = cache
        .unresolved
        .get("Notes/Welcome.md")
        .expect("Welcome has an unresolved link now");
    assert!(
        unresolved.contains_key("New Target"),
        "[[New Target]] should be unresolved; got {:?}",
        unresolved
    );
}

#[test]
fn rename_path_rekeys_the_cache_entry() {
    let (_guard, root) = build_linked_vault();
    let mut cache = MetadataCache::build(&root).unwrap();
    assert!(cache.files.contains_key("Ideas.md"));

    cache.rename_path("Ideas.md", "Concepts.md");
    assert!(
        cache.files.contains_key("Concepts.md"),
        "Ideas.md should be rekeyed to Concepts.md"
    );
    assert!(
        !cache.files.contains_key("Ideas.md"),
        "old Ideas.md key should be gone"
    );
}

/// A rename can turn a file into a note or a note into something else: the
/// first stayed out of the index, the second stayed in it.
#[test]
fn a_rename_to_another_extension_reindexes_the_file() {
    let (_guard, root) = build_linked_vault();
    std::fs::write(root.join("a.txt"), "#fresh and [[Ideas]]").unwrap();
    let mut cache = MetadataCache::build(&root).unwrap();
    let rename = |cache: &mut MetadataCache, from: &str, to: &str| {
        std::fs::rename(root.join(from), root.join(to)).unwrap();
        cache.rename_on_disk(&root, from, to);
    };
    let from_a = |cache: &MetadataCache| {
        let hits = cache.backlinks("Ideas.md");
        hits.into_iter().any(|h| h.source_path.starts_with("a."))
    };

    rename(&mut cache, "a.txt", "a.md");
    let hash = cache.content_hash("a.md").expect("indexed").to_owned();
    assert_eq!(cache.meta[&hash].tags, ["fresh"]);
    assert!(from_a(&cache));

    rename(&mut cache, "a.md", "a.txt");
    assert!(!cache.files.contains_key("a.txt") && !cache.files.contains_key("a.md"));
    assert!(!from_a(&cache));

    // Same size and time, but read as another type.
    std::fs::write(root.join("b.canvas"), "[[Ideas]]").unwrap();
    cache.index_path(&root, "b.canvas").unwrap();
    rename(&mut cache, "b.canvas", "a.md");
    assert!(from_a(&cache));

    // A dot in a folder name is no extension.
    rename(&mut cache, "Notes", "Notes.v2");
    assert!(cache.files.contains_key("Notes.v2/Welcome.md"));
    assert!(!cache.files.contains_key("Notes/Welcome.md"));
}

#[test]
fn graph_edges_flattens_resolved_links() {
    let (_guard, root) = build_linked_vault();
    let cache = MetadataCache::build(&root).unwrap();

    // The cache is the single source of truth the graph view reads from.
    // Two resolved edges exist: root.md -> Notes/Welcome.md and
    // Notes/Welcome.md -> Ideas.md. The unresolved root.md -> Missing must NOT
    // appear (graph_edges only flattens the resolved map).
    let edges = cache.graph_edges();
    assert!(
        edges.contains(&("root.md".to_string(), "Notes/Welcome.md".to_string(), 1)),
        "root.md -> Welcome edge missing; got {edges:?}"
    );
    assert!(
        edges.contains(&("Notes/Welcome.md".to_string(), "Ideas.md".to_string(), 1)),
        "Welcome -> Ideas edge missing; got {edges:?}"
    );
    assert!(
        !edges.iter().any(|(_, t, _)| t == "Missing"),
        "unresolved link leaked into graph edges; got {edges:?}"
    );
    // The same edges that drive the graph must agree with backlinks (inverse).
    let welcome_backlinks = cache.backlinks("Notes/Welcome.md");
    assert!(
        welcome_backlinks.iter().any(|b| b.source_path == "root.md"),
        "graph and backlinks disagree on root.md -> Welcome"
    );
}

#[test]
fn file_tags_returns_per_file_tags_verbatim() {
    // §12 graph tag-coloring: the cache is the single source of truth for the
    // graph's tag coloring, the same way it is for edge coloring. The command
    // (get_file_tags) is a thin wrapper over this method, so exercising the
    // cache path here guarantees tags are reachable + verbatim (no `#` prefix,
    // case preserved) + untagged files appear with an empty vec (the frontend's
    // folder-fallback decision needs to see them, not skip them).
    let dir = tempfile::TempDir::new().expect("create temp vault dir");
    let root = dir.path();
    std::fs::write(
        root.join("a.md"),
        "# A\n\nBody #Todo and #Project\n", // two tags, original case
    )
    .unwrap();
    std::fs::write(root.join("b.md"), "# B plain, no tags\n").unwrap();
    std::fs::write(root.join("c.md"), "# C\n\nshares #todo\n").unwrap();
    let canonical = root.canonicalize().expect("canonicalize vault root");
    let cache = MetadataCache::build(&canonical).unwrap();

    let mut pairs = cache.file_tags();
    pairs.sort_by(|a, b| a.0.cmp(&b.0));
    let as_map: std::collections::HashMap<&str, &Vec<String>> =
        pairs.iter().map(|(p, t)| (p.as_str(), t)).collect();

    // a.md keeps BOTH tags verbatim — no `#`, case preserved (Todo/todo as written).
    let a = as_map.get("a.md").expect("a.md indexed");
    assert_eq!(
        **a,
        vec!["Todo".to_string(), "Project".to_string()],
        "a.md tags should be verbatim [Todo, Project]; got {a:?}"
    );

    // b.md is untagged → empty vec, NOT skipped (the graph's folder-fallback
    // decision needs to see the file).
    let b = as_map.get("b.md").expect("b.md indexed");
    assert!(b.is_empty(), "b.md should have an empty tag vec; got {b:?}");

    // c.md carries its single tag, case preserved (matches the a.md `Todo`
    // only after the frontend lowercases — the raw store keeps them distinct).
    let c = as_map.get("c.md").expect("c.md indexed");
    assert_eq!(
        **c,
        vec!["todo".to_string()],
        "c.md tags should be [todo]; got {c:?}"
    );

    // Output is sorted by path (stable across runs / cache rebuilds).
    let paths: Vec<&str> = pairs.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(
        paths,
        vec!["a.md", "b.md", "c.md"],
        "file_tags should be path-sorted"
    );
}

#[test]
fn frontmatter_is_parsed_and_exposed_on_file_metadata() {
    // The properties panel reads frontmatter from the cache via the
    // get_file_metadata command. This test exercises the underlying cache path
    // (the command is a thin wrapper over these same fields) to guarantee the
    // frontmatter is parsed and reachable by rel -> hash -> FileMetadata.
    let dir = tempfile::TempDir::new().expect("create temp vault dir");
    let root = dir.path();
    std::fs::write(
        root.join("note.md"),
        "---\ntitle: Hello\nstatus: active\n---\n\n# Hello\n\nBody [[Ideas]] #demo\n",
    )
    .unwrap();
    std::fs::write(root.join("Ideas.md"), "# Ideas").unwrap();
    let canonical = root.canonicalize().expect("canonicalize");

    let cache = MetadataCache::build(&canonical).unwrap();
    let file_meta = cache.files.get("note.md").expect("note.md indexed");
    let md = cache
        .meta
        .get(&file_meta.hash)
        .expect("parsed metadata present");

    // Frontmatter parsed into a flat key->value map.
    let fm = md
        .frontmatter
        .as_ref()
        .expect("frontmatter should be parsed");
    assert_eq!(fm.get("title").map(String::as_str), Some("Hello"));
    assert_eq!(fm.get("status").map(String::as_str), Some("active"));

    // Tags parsed too (properties panel renders these alongside frontmatter).
    assert!(
        md.tags.iter().any(|t| t == "demo"),
        "tag #demo should be parsed; got {:?}",
        md.tags
    );
    // The outgoing link is counted and exposed as link_count by the command.
    assert_eq!(md.links.len(), 1, "one [[Ideas]] link expected");

    // A rel that isn't a markdown file returns no entry (command returns empty).
    assert!(
        !cache.files.contains_key("does-not-exist.md"),
        "missing file should have no cache entry"
    );
}

#[test]
fn overlay_draft_surfaces_unsaved_link_in_backlinks_without_disk_write() {
    // EH-0012 (TODO.md §9): a [[wikilink]] typed into an unsaved editor buffer
    // must show up in the target's backlinks() before the buffer is saved.
    // overlay_draft() is the cache-side half of that: it derives link maps
    // from in-memory `content` for `source`, never touching disk.
    let (_guard, root) = build_linked_vault();
    let mut cache = MetadataCache::build(&root).unwrap();

    // Precondition: Ideas.md has no backlink from a brand-new, unsaved file.
    assert!(
        !cache
            .backlinks("Ideas.md")
            .iter()
            .any(|b| b.source_path == "Draft.md"),
        "Draft.md must not backlink Ideas.md before any overlay"
    );

    // Overlay an unsaved draft for a path that doesn't exist on disk yet.
    cache.overlay_draft("Draft.md", "Unsaved thoughts linking to [[Ideas]].");
    assert!(
        !root.join("Draft.md").exists(),
        "overlay_draft must not write anything to disk"
    );

    let bl = cache.backlinks("Ideas.md");
    assert!(
        bl.iter().any(|b| b.source_path == "Draft.md"),
        "Ideas.md should show the draft's unsaved backlink; got {bl:?}"
    );

    // Re-overlaying with a changed buffer (link removed) drops the stale
    // backlink rather than accumulating duplicates.
    cache.overlay_draft("Draft.md", "No links here anymore.");
    let bl_after = cache.backlinks("Ideas.md");
    assert!(
        !bl_after.iter().any(|b| b.source_path == "Draft.md"),
        "stale draft backlink should be gone after re-overlay; got {bl_after:?}"
    );
}
