// Search integration tests: verify content / path / file / tag / property
// matching over a real on-disk fixture vault.
//
// Acceptance coverage:
//   - content term finds the right files
//   - tag:#foo returns only files containing that tag
//   - path:Projects filters by path
//   - [status] matches frontmatter property

mod common;

use jasper_lib::search::{parse_query, ParsedQuery, SearchHit};

// ── helpers ───────────────────────────────────────────────

fn search_vault(root: &std::path::Path, query: &ParsedQuery) -> Vec<SearchHit> {
    jasper_lib::search::search_vault(root, query, &[], &|| false).hits
}

/// Build an extended vault with files needed for search tests.
///
/// Layout:
/// ```
/// <tempdir>/
///   root.md                "# Root\nThis is the root note."
///   Notes/
///     Welcome.md           "# Welcome\n\nSome text [[Ideas]] and #mytag"
///   Projects/
///     alpha.md             frontmatter status:active, content "alpha project details"
///     beta.md              frontmatter status:done, content "beta project done"
///   Tags/
///     tagged.md            "#rust #search content here"
/// ```
fn build_search_vault() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::TempDir::new().expect("create temp vault dir");
    let root = dir.path();

    // root note
    std::fs::write(root.join("root.md"), "# Root\nThis is the root note.").unwrap();

    // Notes folder
    std::fs::create_dir_all(root.join("Notes")).unwrap();
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "# Welcome\n\nSome text [[Ideas]] and #mytag",
    )
    .unwrap();

    // Projects folder with frontmatter
    std::fs::create_dir_all(root.join("Projects")).unwrap();
    std::fs::write(
        root.join("Projects/alpha.md"),
        "---\nstatus: active\n---\n# Alpha\nalpha project details",
    )
    .unwrap();
    std::fs::write(
        root.join("Projects/beta.md"),
        "---\nstatus: done\n---\n# Beta\nbeta project done",
    )
    .unwrap();

    // Tags folder
    std::fs::create_dir_all(root.join("Tags")).unwrap();
    std::fs::write(root.join("Tags/tagged.md"), "#rust #search content here").unwrap();

    let canonical = root.canonicalize().expect("canonicalize vault root");
    (dir, canonical)
}

// ── content-term search ───────────────────────────────────

#[test]
fn content_term_finds_matching_files() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("root note");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        paths.contains(&"root.md"),
        "expected root.md in hits, got: {:?}",
        paths
    );
    // Notes/Welcome.md does not contain "root note"
    assert!(
        !paths.contains(&"Notes/Welcome.md"),
        "Welcome.md should not match 'root note': {:?}",
        paths
    );
}

#[test]
fn content_term_returns_line_no_and_snippet() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("root note");
    let hits = search_vault(&root, &q);
    let hit = hits
        .iter()
        .find(|h| h.rel_path == "root.md")
        .expect("root.md hit not found");
    assert!(
        hit.line_no > 0,
        "line_no should be non-zero for content hit"
    );
    assert!(
        hit.snippet.to_lowercase().contains("root"),
        "snippet should contain 'root': {:?}",
        hit.snippet
    );
}

// ── tag: operator ─────────────────────────────────────────

#[test]
fn tag_filter_returns_only_tagged_files() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("tag:#mytag");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        paths.contains(&"Notes/Welcome.md"),
        "expected Notes/Welcome.md for tag:#mytag, got: {:?}",
        paths
    );
    // Files without #mytag must not appear.
    assert!(
        !paths.contains(&"root.md"),
        "root.md should not match tag:#mytag: {:?}",
        paths
    );
}

#[test]
fn tag_filter_without_hash_prefix_also_works() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("tag:mytag");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        paths.contains(&"Notes/Welcome.md"),
        "tag:mytag (no #) should match Notes/Welcome.md, got: {:?}",
        paths
    );
}

// ── path: operator ────────────────────────────────────────

#[test]
fn path_filter_restricts_to_matching_directory() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("path:Projects");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    // Both Projects files should match.
    assert!(
        paths.iter().all(|p| p.contains("Projects")),
        "path:Projects should return only files under Projects, got: {:?}",
        paths
    );
    assert!(
        paths.len() >= 2,
        "expected at least alpha.md and beta.md, got: {:?}",
        paths
    );
}

#[test]
fn path_filter_excludes_other_directories() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("path:Projects");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        !paths.contains(&"root.md"),
        "root.md should not match path:Projects: {:?}",
        paths
    );
    assert!(
        !paths.iter().any(|p| p.contains("Notes")),
        "Notes files should not match path:Projects: {:?}",
        paths
    );
}

// ── [property] operator ───────────────────────────────────

#[test]
fn property_key_exists_matches_frontmatter_files() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("[status]");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        paths.iter().any(|p| p.contains("alpha")),
        "Projects/alpha.md should match [status], got: {:?}",
        paths
    );
    assert!(
        paths.iter().any(|p| p.contains("beta")),
        "Projects/beta.md should match [status], got: {:?}",
        paths
    );
    // root.md has no frontmatter.
    assert!(
        !paths.contains(&"root.md"),
        "root.md has no frontmatter, should not match [status]: {:?}",
        paths
    );
}

#[test]
fn property_key_value_matches_exact_frontmatter_value() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("[status:active]");
    let hits = search_vault(&root, &q);
    let paths: Vec<&str> = hits.iter().map(|h| h.rel_path.as_str()).collect();
    assert!(
        paths.iter().any(|p| p.contains("alpha")),
        "alpha.md (status:active) should match [status:active], got: {:?}",
        paths
    );
    // beta has status:done, not active.
    assert!(
        !paths.iter().any(|p| p.contains("beta")),
        "beta.md (status:done) should not match [status:active]: {:?}",
        paths
    );
}

// ── matched_operator field ────────────────────────────────

#[test]
fn content_hit_has_content_operator_label() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("details");
    let hits = search_vault(&root, &q);
    assert!(
        hits.iter().all(|h| h.matched_operator == "content"),
        "all plain-term hits should have matched_operator='content': {:?}",
        hits
    );
}

#[test]
fn tag_hit_has_tag_operator_label() {
    let (_guard, root) = build_search_vault();
    let q = parse_query("tag:#mytag");
    let hits = search_vault(&root, &q);
    assert!(
        hits.iter().all(|h| h.matched_operator == "tag"),
        "tag hits should have matched_operator='tag': {:?}",
        hits
    );
}

// ── relevance ranking ─────────────────────────────────────

/// File order of a ranked result list (first occurrence of each path).
fn file_order(hits: &[SearchHit]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hits {
        if !out.contains(&h.rel_path) {
            out.push(h.rel_path.clone());
        }
    }
    out
}

#[test]
fn relevance_orders_name_then_heading_then_body() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    // Walk order is alphabetical-ish; name the weakest file first so a
    // pass can't come from walk order alone.
    std::fs::write(root.join("a body.md"), "some text about gardens\n").unwrap();
    std::fs::write(root.join("b heading.md"), "# Gardens\nintro\n").unwrap();
    std::fs::write(root.join("Gärdens.md"), "nothing relevant\n").unwrap();
    let hits = search_vault(root, &parse_query("gardens"));
    assert_eq!(
        file_order(&hits),
        vec!["Gärdens.md", "b heading.md", "a body.md"],
        "{hits:?}"
    );
    // Scores are non-increasing in result order and carried per hit.
    assert!(hits.windows(2).all(|w| w[0].score >= w[1].score));
    // Filename-only match is reported as a file-level hit with an mtime.
    let name_hit = hits.iter().find(|h| h.rel_path == "Gärdens.md").unwrap();
    assert_eq!(name_hit.matched_operator, "file");
    assert_eq!(name_hit.line_no, 0);
    assert!(name_hit.mtime > 0);
}

#[test]
fn relevance_prefers_adjacent_terms_and_frequency() {
    let dir = tempfile::TempDir::new().unwrap();
    let root = dir.path();
    std::fs::write(
        root.join("a.md"),
        "red things and then, much later, an apple\n",
    )
    .unwrap();
    std::fs::write(root.join("b.md"), "a red apple\n").unwrap();
    std::fs::write(
        root.join("c.md"),
        "red apple\nred apple pie\nred apple tart\n",
    )
    .unwrap();
    let order = file_order(&search_vault(root, &parse_query("red apple")));
    assert_eq!(order, vec!["c.md", "b.md", "a.md"]);
}

/// The files `query` finds in a vault holding `notes`, sorted.
fn found(notes: &[(&str, &str)], query: &str) -> Vec<String> {
    let dir = tempfile::TempDir::new().unwrap();
    for (name, text) in notes {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let mut files = file_order(&search_vault(dir.path(), &parse_query(query)));
    files.sort();
    files
}

#[test]
fn property_keys_match_whatever_their_case() {
    let notes = [
        ("a.md", "---\nStatus: done\n---\n"),
        ("b.md", "---\nstatus: open\n---\n"),
        ("c.md", "---\nÉtat: fini\n---\n"),
    ];
    assert_eq!(found(&notes, "[Status]"), ["a.md", "b.md"]);
    assert_eq!(found(&notes, "[status]"), ["a.md", "b.md"]);
    assert_eq!(found(&notes, "[Status:done]"), ["a.md"]);
    assert_eq!(found(&notes, "[État]"), ["c.md"]);
}

#[test]
fn tag_and_property_filters_combine_with_the_rest_of_the_query() {
    let notes = [
        ("a.md", "---\nstatus: done\n---\n#work\nthe budget\n"),
        ("b.md", "---\nstatus: done\n---\n#work\nother\n"),
        ("budget.md", "---\nstatus: done\n---\n#work\n"),
    ];
    assert_eq!(found(&notes, "tag:#work budget"), ["a.md", "budget.md"]);
    assert_eq!(found(&notes, "[status:done] budget"), ["a.md", "budget.md"]);
    assert_eq!(found(&notes, "tag:#work /bud.et/"), ["a.md"]);
    assert_eq!(found(&notes, "tag:#work line:5"), ["a.md", "b.md"]);
    assert!(found(&notes, "tag:#work line:999").is_empty());
    assert!(found(&notes, "tag:#work section:None").is_empty());
    assert_eq!(found(&notes, "tag:#work").len(), 3);
}

#[test]
fn tag_filter_finds_frontmatter_and_nested_tags() {
    let notes = [
        ("list.md", "---\ntags: [home, work]\n---\n#workshop\n"),
        ("block.md", "---\nTags:\n  - Work/deep\n---\n"),
        ("text.md", "---\ntag: work\n---\n"),
        ("nested.md", "#work/x here\n"),
        ("workshop.md", "---\ntags: [workshop]\n---\n#workshop\n"),
    ];
    assert_eq!(
        found(&notes, "tag:#work"),
        ["block.md", "list.md", "nested.md", "text.md"]
    );
    assert_eq!(found(&notes, "tag:work/x"), ["nested.md"]);
}

#[test]
fn words_match_across_the_note_and_its_name() {
    let notes = [
        (
            "apart.md",
            "---\nx: 1\n---\nThe Café opens\n\nnew\nbudget for it, new\n",
        ),
        ("Budget 2027.md", "the cafe only\n"),
        ("one.md", "cafe and nothing else\n"),
        ("same.md", "cafe budget\ncafe alone\n"),
    ];
    let both = ["Budget 2027.md", "apart.md", "same.md"];
    assert_eq!(found(&notes, "cafe budget"), both);
    assert_eq!(found(&notes, "budget /caf. /"), both);
    assert_eq!(found(&notes, "/^budget/ /opens$/"), ["apart.md"]);
    assert!(
        found(&notes, "/budget 2027/").is_empty(),
        "regexes read lines"
    );
    assert!(found(&notes, "cafe budget missing").is_empty());

    let dir = tempfile::TempDir::new().unwrap();
    for (name, text) in notes {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let hits = search_vault(dir.path(), &parse_query("cafe new budget"));
    // The fewest lines that show every word.
    let lines: Vec<_> = hits.iter().map(|h| (h.line_no, &*h.snippet)).collect();
    assert_eq!(lines, [(4, "The Café opens"), (7, "budget for it, new")]);
    // Words together rank first, and then only the lines that have them all.
    let hits = search_vault(dir.path(), &parse_query("cafe budget"));
    assert_eq!(file_order(&hits)[0], "same.md");
    assert_eq!(hits.iter().filter(|h| h.rel_path == "same.md").count(), 1);
}

#[test]
fn a_section_or_line_must_hold_every_word_itself() {
    let text = "# Plan\nred\n```\n# Other\n```\napple\n# Other\nred\n";
    let notes = [("a.md", text), ("apple.md", "# Plan\nred\n")];
    assert_eq!(found(&notes, "section:plan red apple"), ["a.md"]);
    assert!(found(&notes, "section:other red apple").is_empty());
    assert!(found(&notes, "line:2 red apple").is_empty());
    assert_eq!(found(&notes, "line:2 red").len(), 2);
}
