use std::fs;
use std::path::PathBuf;

use super::rewriter::rewrite_text;
use super::*;

fn fixture() -> PathBuf {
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
