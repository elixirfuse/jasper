use std::fs;
use std::path::PathBuf;

use super::parser::parse_one;
use super::rewriter::rewrite_text;
use super::*;

fn fixture() -> PathBuf {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "jasper_meta_{}_{}_{}",
        std::process::id(),
        n,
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
fn backlinks_one_hit_per_link_to_target() {
    // Regression (#1): the source file links to BOTH [[Ideas]] and [[Other]].
    // The old code pushed a hit for every link in the file once the file
    // referenced the target at all, so Ideas.md came back with two hits — one
    // carrying link_text "Other" and the wrong line. Exactly one hit expected,
    // with the correct text and line.
    let root = fixture();
    let cache = MetadataCache::build(&root).unwrap();
    let bl = cache.backlinks("Ideas.md");
    assert_eq!(bl.len(), 1, "exactly one backlink to Ideas.md; got {bl:?}");
    assert_eq!(bl[0].source_path, "Notes/Welcome.md");
    assert_eq!(
        bl[0].link_text, "Ideas",
        "wrong link attributed; got {bl:?}"
    );
    assert_eq!(bl[0].line_no, 3, "line of the [[Ideas]] link; got {bl:?}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn meta_map_does_not_leak_on_reindex() {
    // Regression (#2): every content change inserts a new hash-keyed `meta`
    // entry; without a sweep, editing a file repeatedly grows `meta` unbounded.
    // After several reindexes `meta` must hold only live content hashes.
    let root = fixture();
    let mut cache = MetadataCache::build(&root).unwrap();
    // Distinct lengths so the mtime/size short-circuit never fires.
    for body in ["v1", "v22", "v333", "v4444"] {
        std::fs::write(root.join("Ideas.md"), body).unwrap();
        cache.index_path(&root, "Ideas.md").unwrap();
    }
    assert_eq!(
        cache.meta.len(),
        cache.files.len(),
        "orphan metadata leaked: meta={} files={}",
        cache.meta.len(),
        cache.files.len()
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn incremental_reindex_matches_full_rebuild() {
    // #16: editing an existing file's content recomputes only that source's
    // edges — the result must be identical to a full rebuild of the same disk
    // state (correctness guard for the incremental path).
    let root = fixture();
    let mut cache = MetadataCache::build(&root).unwrap();
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "now links [[root]] not ideas",
    )
    .unwrap();
    cache.index_path(&root, "Notes/Welcome.md").unwrap();
    let full = MetadataCache::build(&root).unwrap();
    assert_eq!(cache.resolved, full.resolved, "resolved maps diverge");
    assert_eq!(cache.unresolved, full.unresolved, "unresolved maps diverge");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn index_path_short_circuits_unchanged_file() {
    // #17: an unchanged file (same mtime+size) must not re-hash/re-parse or
    // mutate the cache. Reindexing is a no-op on the fingerprint.
    let root = fixture();
    let mut cache = MetadataCache::build(&root).unwrap();
    let before = cache.files.get("Ideas.md").unwrap().clone();
    let meta_len = cache.meta.len();
    cache.index_path(&root, "Ideas.md").unwrap();
    assert_eq!(cache.files.get("Ideas.md").unwrap(), &before);
    assert_eq!(cache.meta.len(), meta_len);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn resolve_target_duplicate_stem_is_deterministic() {
    // #19: with duplicate stems, resolution must be order-independent. Shortest
    // path wins (Obsidian's closest-to-root rule), regardless of input order.
    let a = "Notes/Welcome.md".to_string();
    let b = "Archive/Sub/Welcome.md".to_string();
    let forward = vec![a.clone(), b.clone()];
    let reverse = vec![b, a.clone()];
    assert_eq!(resolve_target("Welcome", &forward), Some(a.clone()));
    assert_eq!(resolve_target("Welcome", &reverse), Some(a));
}

#[test]
fn resolve_target_matches_basename_with_extension() {
    // A1: an embed target carrying an extension (a pasted image) resolves to the
    // attachment by basename, so `![[Pasted-1.png]]` renders as an <img> instead
    // of an `embed-unresolved` span.
    let files = vec![
        "attachments/Pasted-1.png".to_string(),
        "Notes/Welcome.md".to_string(),
    ];
    assert_eq!(
        resolve_target("Pasted-1.png", &files),
        Some("attachments/Pasted-1.png".to_string())
    );
}

#[test]
fn resolve_target_prefers_shallower_not_shorter_string() {
    // A5: duplicate stems tiebreak on path DEPTH (closest to root), not byte
    // length. `Projects/x.md` (depth 1, 13 bytes) must beat `a/b/x.md`
    // (depth 2, 8 bytes) — the old `a.len()` tiebreak picked the deeper file.
    let deep = "a/b/x.md".to_string();
    let shallow = "Projects/x.md".to_string();
    assert_eq!(
        resolve_target("x", &[deep.clone(), shallow.clone()]),
        Some(shallow.clone())
    );
    // Order-independent.
    assert_eq!(resolve_target("x", &[shallow.clone(), deep]), Some(shallow));
}

#[test]
fn backlink_index_incremental_matches_full_rebuild() {
    // H1: the reverse backlink index must stay correct after an incremental
    // edit. When Welcome stops linking [[Ideas]], Ideas.md's backlinks must drop
    // it — identical to a full rebuild of the same disk state.
    let root = fixture();
    let mut cache = MetadataCache::build(&root).unwrap();
    assert!(!cache.backlinks("Ideas.md").is_empty());
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "now links [[root]] not ideas",
    )
    .unwrap();
    cache.index_path(&root, "Notes/Welcome.md").unwrap();
    let full = MetadataCache::build(&root).unwrap();
    assert_eq!(
        cache.backlinks("Ideas.md"),
        full.backlinks("Ideas.md"),
        "incremental reverse index diverged from full rebuild"
    );
    assert!(
        cache.backlinks("Ideas.md").is_empty(),
        "Welcome no longer links Ideas, so Ideas has no backlinks"
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rename_path_rekeys_folder_children() {
    // #6a: renaming a folder must re-key every child cache entry under the old
    // prefix, not just an exact-path match. Otherwise children stay keyed under
    // the old path until the next full-vault reopen.
    let root = fixture();
    let mut cache = MetadataCache::build(&root).unwrap();
    assert!(cache.files.contains_key("Notes/Welcome.md"));
    cache.rename_path("Notes", "Archive");
    assert!(
        !cache.files.contains_key("Notes/Welcome.md"),
        "old folder key survived: {:?}",
        cache.files.keys().collect::<Vec<_>>()
    );
    assert!(
        cache.files.contains_key("Archive/Welcome.md"),
        "child not re-keyed under new folder: {:?}",
        cache.files.keys().collect::<Vec<_>>()
    );
    // Non-folder siblings are untouched.
    assert!(cache.files.contains_key("Ideas.md"));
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
fn rewrite_text_preserves_non_ascii_content() {
    // Regression test: rewrite_text used to reconstruct output by casting
    // raw bytes to `char` (`bytes[i] as char`), which is only valid for
    // ASCII (0-127) — any multi-byte UTF-8 character elsewhere in the text
    // got silently mangled into mojibake on every rewrite pass.
    let text = "café ☕ 日本語 [[Old]] more café text and `[[Old]]` café in code";
    let (out, count) = rewrite_text(text, "Old", "New");
    assert_eq!(count, 1);
    assert!(out.contains("[[New]]"), "{out}");
    assert!(out.contains("`[[Old]]`"), "{out}");
    assert!(
        out.contains("café") && out.contains("☕") && out.contains("日本語"),
        "non-ASCII content must survive a rewrite pass unmangled: {out}"
    );
    // Byte-for-byte identical apart from the rewritten link.
    assert_eq!(
        out,
        "café ☕ 日本語 [[New]] more café text and `[[Old]]` café in code"
    );
}

#[test]
fn rewrite_text_leading_space_preserves_suffix() {
    // Regression (#3): `strip_link_suffix` trims, so the old `&target[bare.len()..]`
    // slice started mid-token for a leading-space target, producing garbage like
    // `[[Newd#sec]]`. Must yield `[[New#sec]]`.
    let (out, count) = rewrite_text("see [[ Old#sec]]", "Old", "New");
    assert_eq!(count, 1, "{out}");
    assert!(out.contains("[[New#sec]]"), "got {out}");
    assert!(!out.contains("Newd"), "suffix slice corrupted: {out}");
}

#[test]
fn rewrite_text_matches_non_ascii_uppercase() {
    // Regression (#4): `eq_ignore_ascii_case` folds only 0-127, so an uppercase
    // non-ASCII link (`[[CAFÉ]]`) did not match stem `Café` even though the
    // resolver (Unicode `to_lowercase`) considers them the same note.
    let (out, count) = rewrite_text("[[CAFÉ]]", "Café", "Coffee");
    assert_eq!(count, 1, "non-ASCII uppercase link must match; got {out}");
    assert!(out.contains("[[Coffee]]"), "{out}");
}

#[test]
fn rewrite_text_embed_is_rewritten() {
    // `![[embed]]` must rewrite the stem and keep the embed `!`.
    let (out, count) = rewrite_text("![[Old]] and [[Old]]", "Old", "New");
    assert_eq!(count, 2, "{out}");
    assert!(out.starts_with("![[New]]"), "{out}");
    assert!(out.contains("and [[New]]"), "{out}");
}

#[test]
fn rewrite_text_inline_triple_backtick_does_not_swallow_links() {
    // Regression (#5): a mid-line ` ```code``` ` used to flip the scanner into
    // fenced mode with no same-line close, silently stopping rewrites for the
    // rest of the document. The link after it must still rewrite.
    let (out, count) = rewrite_text("[[Old]] ```code``` [[Old]]", "Old", "New");
    assert_eq!(count, 2, "link after inline fence was swallowed: {out}");
    assert!(out.starts_with("[[New]]"), "{out}");
    assert!(out.ends_with("[[New]]"), "{out}");
    assert!(out.contains("```code```"), "inline code mangled: {out}");
}

#[test]
fn parse_one_inline_triple_backtick_does_not_swallow_links() {
    // Same regression (#5) for the line-numbered scanner feeding the cache.
    let md = "line1 [[A]]\n[[B]] ```x``` [[C]]\n";
    let parsed = super::parser::parse_one(md);
    let targets: Vec<&str> = parsed.links.iter().map(|l| l.link.as_str()).collect();
    assert_eq!(targets, vec!["A", "B", "C"], "got {targets:?}");
    // Line numbers survive: A on line 1, B and C on line 2.
    assert_eq!(parsed.links[0].line, 1);
    assert_eq!(parsed.links[1].line, 2);
    assert_eq!(parsed.links[2].line, 2);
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
fn rewrite_links_file_rename_updates_stem_and_path_form() {
    // #6b: a file rename rewrites BOTH `[[Welcome]]` (stem) and the path-form
    // `[[Notes/Welcome]]` link, matching Obsidian.
    let root = fixture();
    std::fs::write(
        root.join("root.md"),
        "see [[Notes/Welcome]] and [[Welcome]]",
    )
    .unwrap();
    let report = rewrite_links(&root, "Notes/Welcome.md", "Notes/Renamed.md").unwrap();
    let content = std::fs::read_to_string(root.join("root.md")).unwrap();
    assert!(
        content.contains("[[Notes/Renamed]]"),
        "path-form link not rewritten: {content}"
    );
    assert!(
        content.contains("[[Renamed]]"),
        "stem-form link not rewritten: {content}"
    );
    assert_eq!(report.links_touched, 2);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rewrite_links_folder_rename_updates_prefix_only() {
    // #6b: a folder rename rewrites the folder prefix of path-form links
    // (`[[Notes/Welcome]]` → `[[Archive/Welcome]]`) but must NOT touch a
    // stem-form `[[Welcome]]` (which points at a note, not the folder).
    let root = fixture();
    std::fs::write(
        root.join("root.md"),
        "see [[Notes/Welcome]] and [[Welcome]]",
    )
    .unwrap();
    let report = rewrite_links(&root, "Notes", "Archive").unwrap();
    let content = std::fs::read_to_string(root.join("root.md")).unwrap();
    assert!(
        content.contains("[[Archive/Welcome]]"),
        "folder prefix not rewritten: {content}"
    );
    assert!(
        content.contains("[[Welcome]]"),
        "stem-form link wrongly rewritten by folder rename: {content}"
    );
    assert_eq!(report.links_touched, 1);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rewrite_links_report_names_the_touched_files() {
    // Regression test: `touched_files` must be collected DURING the rewrite
    // pass, not derived by re-scanning for the old stem afterwards — by the
    // time a re-scan could run, the content already reads the new stem, so a
    // post-hoc scan for the old one always comes back empty.
    let root = fixture();
    let report = rewrite_links(&root, "Ideas.md", "Concepts.md").unwrap();
    assert_eq!(
        report.touched_files,
        vec!["Notes/Welcome.md".to_string()],
        "must name exactly the file whose content was rewritten"
    );
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rewrite_links_skips_notes_over_the_text_size_cap() {
    // Stat-before-read: a note just over MAX_TEXT_FILE_SIZE is skipped whole —
    // never read into memory, never rewritten — so it stays out of the OOM
    // vector an uncapped per-note `read_to_string` would be.
    let root = fixture();
    let big = root.join("huge.md");
    let mut text = String::from("see [[Ideas]]\n");
    text.push_str(&"x".repeat(crate::fsio::MAX_TEXT_FILE_SIZE as usize));
    std::fs::write(&big, &text).unwrap();

    let report = rewrite_links(&root, "Ideas.md", "Concepts.md").unwrap();
    // Only the under-cap file was rewritten.
    assert_eq!(report.touched_files, vec!["Notes/Welcome.md".to_string()]);
    assert_eq!(report.links_touched, 1);
    // The oversized note is byte-identical: its link was left as written.
    assert_eq!(std::fs::read_to_string(&big).unwrap(), text);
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

#[test]
fn parse_one_skips_frontmatter_links_and_keeps_body_line_numbers() {
    let md = "---\nref: [[Secret]]\n---\n\nBody [[Real]]\n";
    let meta = crate::metadata::parser::parse_one(md);
    assert!(
        !meta.links.iter().any(|l| l.link == "Secret"),
        "frontmatter wikilink leaked into metadata links: {:?}",
        meta.links
    );
    assert_eq!(meta.links.len(), 1);
    assert_eq!(meta.links[0].link, "Real");
    assert_eq!(meta.links[0].line, 5);
}

#[test]
fn parse_canvas_indexes_group_background_alongside_file_and_text_links() {
    let raw = serde_json::json!({
        "nodes": [
            { "id": "f1", "type": "file", "file": "Notes/Welcome.md", "x": 0, "y": 0, "width": 200, "height": 100 },
            { "id": "g1", "type": "group", "label": "BG", "background": "Assets/bg.png", "x": 0, "y": 0, "width": 400, "height": 300 },
            { "id": "t1", "type": "text", "text": "See [[Ideas]] #work", "x": 10, "y": 10, "width": 100, "height": 60 }
        ],
        "edges": []
    })
    .to_string();
    let meta = crate::metadata::parser::parse_canvas(&raw);
    let links: Vec<&str> = meta.links.iter().map(|l| l.link.as_str()).collect();
    assert!(links.contains(&"Notes/Welcome.md"), "{links:?}");
    assert!(links.contains(&"Assets/bg.png"), "{links:?}");
    assert!(links.contains(&"Ideas"), "{links:?}");
    assert!(meta.tags.iter().any(|t| t == "work"), "{:?}", meta.tags);
}

#[test]
fn rewrite_links_updates_canvas_file_nodes_text_wikilinks_and_preserves_extra() {
    let root = fixture();
    let canvas_path = root.join("Board.canvas");
    let raw = serde_json::json!({
        "customRoot": 42,
        "nodes": [
            { "id": "f1", "type": "file", "file": "Notes/Welcome.md", "extraField": "keep", "x": 0, "y": 0, "width": 200, "height": 100 },
            { "id": "t1", "type": "text", "text": "Link [[Notes/Welcome#Top|Alias]] and [[Welcome]]", "x": 10, "y": 10, "width": 100, "height": 60 }
        ],
        "edges": []
    })
    .to_string();
    std::fs::write(&canvas_path, raw).unwrap();

    let report = rewrite_links(&root, "Notes/Welcome.md", "Notes/Renamed.md").unwrap();
    assert!(
        report.touched_files.contains(&"Board.canvas".to_string()),
        "{:?}",
        report.touched_files
    );
    let updated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&canvas_path).unwrap()).unwrap();
    assert_eq!(updated["customRoot"], 42);
    assert_eq!(updated["nodes"][0]["file"], "Notes/Renamed.md");
    assert_eq!(updated["nodes"][0]["extraField"], "keep");
    let text = updated["nodes"][1]["text"].as_str().unwrap();
    assert!(text.contains("[[Notes/Renamed#Top|Alias]]"), "{text}");
    assert!(text.contains("[[Renamed]]"), "{text}");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rewrite_links_updates_canvas_group_background_and_image_file_node() {
    let root = fixture();
    let canvas_path = root.join("Media.canvas");
    let raw = serde_json::json!({
        "nodes": [
            { "id": "g1", "type": "group", "background": "img/hero.png", "backgroundStyle": "ratio", "x": 0, "y": 0, "width": 400, "height": 300 },
            { "id": "f1", "type": "file", "file": "img/hero.png", "x": 10, "y": 10, "width": 200, "height": 200 }
        ],
        "edges": []
    })
    .to_string();
    std::fs::write(&canvas_path, raw).unwrap();

    let report = rewrite_links(&root, "img/hero.png", "assets/banner.png").unwrap();
    assert_eq!(report.links_touched, 2);
    assert_eq!(report.touched_files, vec!["Media.canvas".to_string()]);
    let updated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&canvas_path).unwrap()).unwrap();
    assert_eq!(updated["nodes"][0]["background"], "assets/banner.png");
    assert_eq!(updated["nodes"][1]["file"], "assets/banner.png");
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn rewrite_links_folder_rename_updates_canvas_and_skips_oversized() {
    let root = fixture();
    let canvas_path = root.join("FolderRef.canvas");
    let raw = serde_json::json!({
        "nodes": [
            { "id": "f1", "type": "file", "file": "Notes/Welcome.md", "x": 0, "y": 0, "width": 200, "height": 100 },
            { "id": "g1", "type": "group", "background": "Notes/bg.png", "x": 0, "y": 0, "width": 400, "height": 300 },
            { "id": "t1", "type": "text", "text": "See [[Notes/Welcome]]", "x": 0, "y": 0, "width": 100, "height": 60 }
        ],
        "edges": []
    })
    .to_string();
    std::fs::write(&canvas_path, raw).unwrap();

    let big_canvas = root.join("Huge.canvas");
    let mut big_str =
        String::from(r#"{"nodes":[{"id":"f1","type":"file","file":"Notes/Welcome.md","pad":""#);
    big_str.push_str(&"a".repeat(crate::fsio::MAX_TEXT_FILE_SIZE as usize));
    big_str.push_str(r#"","x":0,"y":0,"width":10,"height":10}],"edges":[]}"#);
    std::fs::write(&big_canvas, &big_str).unwrap();

    let report = rewrite_links(&root, "Notes", "Archive").unwrap();
    assert!(report
        .touched_files
        .contains(&"FolderRef.canvas".to_string()));
    assert!(!report.touched_files.contains(&"Huge.canvas".to_string()));
    let updated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&canvas_path).unwrap()).unwrap();
    assert_eq!(updated["nodes"][0]["file"], "Archive/Welcome.md");
    assert_eq!(updated["nodes"][1]["background"], "Archive/bg.png");
    assert_eq!(updated["nodes"][2]["text"], "See [[Archive/Welcome]]");
    assert_eq!(std::fs::read_to_string(&big_canvas).unwrap(), big_str);
    std::fs::remove_dir_all(&root).ok();
}

#[test]
fn crlf_frontmatter_is_skipped_by_the_index_and_rewritten_by_tag_rename() {
    // Windows line endings. `extract_frontmatter` and the plugin metadata
    // parser already read this block as frontmatter; the index and tag
    // rename must agree with them.
    let md = "---\r\nstatus: #active\r\nref: \"[[Secret]]\"\r\ntags: [old]\r\n---\r\nBody #old [[Real]]\r\n";

    let doc = crate::parse::extract(md);
    assert!(
        !doc.tags.iter().any(|t| t.contains("active")),
        "YAML value indexed as an inline tag: {:?}",
        doc.tags
    );
    let meta = crate::metadata::parser::parse_one(md);
    assert_eq!(meta.links.len(), 1, "{:?}", meta.links);
    assert_eq!(meta.links[0].link, "Real");
    assert_eq!(meta.links[0].line, 6);

    let mapper = super::tag_rename::TagMapper::new("old", "new");
    let (out, n) = super::tag_rename::rewrite_tags_in_text(md, &mapper);
    assert_eq!(n, 2, "{out:?}");
    assert!(out.contains("tags: [new]\r\n"), "{out:?}");
    assert!(out.contains("Body #new"), "{out:?}");
}

#[test]
fn a_byte_order_mark_hides_no_frontmatter() {
    let md = "\u{feff}---\nstatus: #active\ntags: [old]\n---\n# Title\nBody #old [[Real]]\n";
    let meta = crate::metadata::parser::parse_one(md);
    assert_eq!(meta.frontmatter.unwrap()["status"], "#active");
    assert_eq!(
        meta.frontmatter_raw.as_deref(),
        Some("status: #active\ntags: [old]")
    );
    assert_eq!((meta.links.len(), meta.links[0].line), (1, 6));
    assert!(
        !meta.tags.iter().any(|t| t.contains("active")),
        "{:?}",
        meta.tags
    );
    assert_eq!(crate::parse::frontmatter_tags(md), ["old"]);
    let html = crate::parse::render(md, |t| Some(t.to_string()));
    assert!(!html.contains("status"), "{html}");

    // Writers keep the mark first.
    let mapper = super::tag_rename::TagMapper::new("old", "new");
    let (out, n) = super::tag_rename::rewrite_tags_in_text(md, &mapper);
    assert_eq!(n, 2, "{out:?}");
    assert!(out.starts_with("\u{feff}---\n"), "{out:?}");
    let out = crate::cli::ops::insert_text(md, "top", None, false, true).unwrap();
    assert!(
        out.starts_with("\u{feff}---\n") && out.contains("---\ntop\n"),
        "{out:?}"
    );
}

#[test]
fn a_rename_leaves_links_to_another_note_of_the_same_name_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("a")).unwrap();
    std::fs::create_dir_all(root.join("b")).unwrap();
    // On disk already: the pass runs after the rename of b/Note.md.
    std::fs::write(root.join("a/Note.md"), "a").unwrap();
    std::fs::write(root.join("b/Renamed.md"), "b").unwrap();
    let src = "[[Note]] and [[b/Note]]";
    std::fs::write(root.join("Links.md"), src).unwrap();
    let report = rewrite_links(root, "b/Note.md", "b/Renamed.md").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("Links.md")).unwrap(),
        "[[Note]] and [[b/Renamed]]",
        "[[Note]] resolves to a/Note.md"
    );
    assert_eq!(report.links_touched, 1);
}

#[test]
fn a_rename_onto_a_name_taken_elsewhere_writes_the_path_form() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::write(root.join("Taken.md"), "other").unwrap();
    std::fs::write(root.join("b/Taken.md"), "renamed from b/Old.md").unwrap();
    std::fs::write(root.join("Links.md"), "[[Old|x]]").unwrap();
    rewrite_links(root, "b/Old.md", "b/Taken.md").unwrap();
    assert_eq!(
        std::fs::read_to_string(root.join("Links.md")).unwrap(),
        "[[b/Taken|x]]",
        "[[Taken]] would open Taken.md"
    );
}

#[test]
fn a_move_does_not_rewrite_files_whose_links_stay_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("b")).unwrap();
    std::fs::write(root.join("b/Note.md"), "moved").unwrap();
    std::fs::write(root.join("Links.md"), "[[note]]").unwrap();
    let report = rewrite_links(root, "Note.md", "b/Note.md").unwrap();
    assert!(report.touched_files.is_empty(), "{report:?}");
    assert_eq!(
        std::fs::read_to_string(root.join("Links.md")).unwrap(),
        "[[note]]"
    );
}

#[test]
fn odd_character_boundaries_do_not_panic_the_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("Neu")).unwrap();
    std::fs::write(root.join("Neu/x.md"), "x").unwrap();
    // U+0130 lowercases to three bytes, U+212A (Kelvin) to one: the lowercase
    // match and the original text disagree on byte offsets.
    std::fs::write(
        root.join("Links.md"),
        "[[\u{212a}/\u{e9}]] [[\u{e9}\u{e9}]]",
    )
    .unwrap();
    std::fs::write(
        root.join("B.canvas"),
        "{\"nodes\":[{\"type\":\"file\",\"file\":\"\u{212a}/\u{e9}.md\"}]}",
    )
    .unwrap();
    rewrite_links(root, "k", "Neu").unwrap();
    rewrite_links(root, "\u{e9}\u{e9}", "Neu").unwrap();
    rewrite_links(root, "x.md", "\u{e9}\u{e9}").unwrap();
}

/// A vault as it is on disk right after the rename, and one note of links.
fn renamed_vault(files: &[&str], links: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for rel in files {
        let abs = dir.path().join(rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(abs, "x").unwrap();
    }
    std::fs::write(dir.path().join("Links.md"), links).unwrap();
    dir
}

fn links_after(files: &[&str], links: &str, old: &str, new: &str) -> String {
    let dir = renamed_vault(files, links);
    rewrite_links(dir.path(), old, new).unwrap();
    std::fs::read_to_string(dir.path().join("Links.md")).unwrap()
}

#[test]
fn a_rename_updates_every_form_that_opened_the_note() {
    assert_eq!(
        links_after(
            &["P/Deep/New.md"],
            "[[Spec.md]] [[Deep/Spec]] [[deep/spec.md#H|x]] [[P/Deep/Spec]] [[spec]]",
            "P/Deep/Spec.md",
            "P/Deep/New.md",
        ),
        "[[New.md]] [[P/Deep/New]] [[P/Deep/New.md#H|x]] [[P/Deep/New]] [[New]]"
    );
    // Typed composed, on disk decomposed (a file that came from macOS).
    assert_eq!(
        links_after(&["Bar.md"], "[[Caf\u{e9}]]", "Cafe\u{301}.md", "Bar.md"),
        "[[Bar]]"
    );
    // A partial path that names another folder is another note.
    assert_eq!(
        links_after(&["New.md"], "[[Other/Spec]]", "Spec.md", "New.md"),
        "[[Other/Spec]]"
    );
    // A move back to the root: the short form is enough again.
    assert_eq!(
        links_after(&["Note.md"], "[[a/Note]]", "a/Note.md", "Note.md"),
        "[[Note]]"
    );
}

#[test]
fn a_rename_keeps_the_escaped_pipe_of_a_table_link() {
    let (out, n) = rewrite_text("| [[Old\\|a]] | [[Old#H\\|b]] |", "Old", "New");
    assert_eq!(out, "| [[New\\|a]] | [[New#H\\|b]] |");
    assert_eq!(n, 2);
    let meta = parse_one("| [[Old\\|a]] |");
    assert_eq!(
        (meta.links[0].link.as_str(), meta.links[0].display.as_str()),
        ("Old", "a")
    );
    assert_eq!(meta.rich_links[0].link, "Old");
}

#[test]
fn a_folder_rename_updates_only_links_that_would_break() {
    assert_eq!(
        links_after(
            &["P/Shallow/Spec.md", "P/Shallow/pic.png"],
            "[[Spec]] [[Deep/Spec]] [[P/Deep/Spec]] ![[Deep/pic.png|9]] [[P/Deep/Gone]] [[Deep]]",
            "P/Deep",
            "P/Shallow",
        ),
        "[[Spec]] [[P/Shallow/Spec]] [[P/Shallow/Spec]] ![[P/Shallow/pic.png|9]] \
         [[P/Shallow/Gone]] [[Deep]]"
    );
    // The other Spec wins the short name now: the link keeps its note.
    assert_eq!(
        links_after(&["b/Spec.md", "z/Spec.md"], "[[Spec]]", "a", "z"),
        "[[z/Spec]]"
    );
}

#[test]
fn renaming_an_attachment_or_canvas_updates_links_in_notes() {
    assert_eq!(
        links_after(
            &["a/image.png", "b/other.png"],
            "![[photo.png|300]] ![[a/photo.png]] [[other.png]] [[photo.pngx]]",
            "a/photo.png",
            "a/image.png",
        ),
        "![[image.png|300]] ![[a/image.png]] [[other.png]] [[photo.pngx]]"
    );
    assert_eq!(
        links_after(
            &["a/pic.png", "pic.png"],
            "![[photo.png]]",
            "a/photo.png",
            "a/pic.png"
        ),
        "![[a/pic.png]]",
        "the name is taken by a file closer to the root"
    );
    assert_eq!(
        links_after(
            &["x/B2.canvas"],
            "[[Board.canvas]] [[Board]] [[x/Board]]",
            "x/Board.canvas",
            "x/B2.canvas",
        ),
        "[[B2.canvas]] [[B2]] [[x/Board]]",
        "a root-relative path without `.canvas` never opened the canvas"
    );
    // A plain move leaves valid links, and files, alone.
    let dir = renamed_vault(&["b/photo.png"], "![[photo.png]]");
    let report = rewrite_links(dir.path(), "photo.png", "b/photo.png").unwrap();
    assert!(report.touched_files.is_empty(), "{report:?}");
}
