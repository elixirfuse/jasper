//! Every link form the app writes (wikilinks on or off, shortest / relative /
//! absolute paths) is indexed, rendered and resolved to the same note.

use std::path::{Path, PathBuf};

use super::parser::parse_one;
use super::MetadataCache;

fn vault(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let abs = dir.path().join(rel);
        std::fs::create_dir_all(abs.parent().unwrap()).unwrap();
        std::fs::write(abs, text).unwrap();
    }
    // macOS hands out a symlinked temp folder, which the vault check refuses.
    let root = dir.path().canonicalize().unwrap();
    (dir, root)
}

/// `(source, line)` of every backlink to `target`, sorted.
fn backlinks(root: &Path, target: &str) -> Vec<(String, usize)> {
    let cache = MetadataCache::build(root).unwrap();
    let hits = cache.backlinks(target).into_iter();
    let mut out: Vec<_> = hits.map(|h| (h.source_path, h.line_no)).collect();
    out.sort();
    out
}

#[test]
fn every_written_link_form_is_a_backlink() {
    let (_dir, root) = vault(&[
        ("B/My Note.md", "# Target\n"),
        ("A/wiki.md", "[[My Note]]"),
        ("A/wiki abs.md", "[[B/My Note]]"),
        ("A/wiki rel.md", "[[../B/My Note|x]]"),
        ("A/md short.md", "x\n\n[t](My%20Note.md)"),
        ("A/md abs.md", "[t](B/My%20Note.md#Part)"),
        ("A/md rel.md", "[t](../B/My%20Note.md \"title\")"),
        ("A/md angle.md", "[t](<../B/My Note.md>)"),
        ("B/md same.md", "---\na: 1\n---\n[t](My%20Note.md)"),
    ]);
    let want = [
        ("A/md abs.md", 1),
        ("A/md angle.md", 1),
        ("A/md rel.md", 1),
        ("A/md short.md", 3),
        ("A/wiki abs.md", 1),
        ("A/wiki rel.md", 1),
        ("A/wiki.md", 1),
        ("B/md same.md", 4),
    ];
    assert_eq!(
        backlinks(&root, "B/My Note.md"),
        want.map(|(s, l)| (s.to_owned(), l))
    );
}

#[test]
fn one_file_recompute_and_drafts_know_the_source_folder() {
    let (_dir, root) = vault(&[
        ("README.md", ""),
        ("A/README.md", ""),
        ("A/Index.md", "nothing yet"),
    ]);
    let mut cache = MetadataCache::build(&root).unwrap();
    std::fs::write(root.join("A/Index.md"), "[up](README.md) [[../README]]").unwrap();
    cache.index_path(&root, "A/Index.md").unwrap();
    assert_eq!(cache.backlinks("A/README.md").len(), 1);
    assert_eq!(cache.backlinks("README.md").len(), 1);

    cache.overlay_draft("A/Index.md", "[up](README.md) [also](./README.md)");
    assert_eq!(cache.backlinks("A/README.md").len(), 2);
    assert_eq!(cache.backlinks("README.md").len(), 0);
}

#[test]
fn urls_code_and_anchors_are_not_note_links() {
    let md = "[a](https://x.y/Note.md) [b](mailto:a@b.c) [c](#Part) `[d](Note.md)`\n\
              ```\n[e](Note.md)\n```\n[f]() <https://x.y>\n";
    assert!(parse_one(md).links.is_empty(), "{:?}", parse_one(md).links);
}

#[test]
fn plugins_get_markdown_links_in_text_order() {
    let md = "é [[One]] [two](Two%20B.md#H) ![p](../p.png) [[Three]]";
    let meta = parse_one(md);
    let order: Vec<&str> = meta.links.iter().map(|l| l.link.as_str()).collect();
    assert_eq!(order, ["One", "Two B.md#H", "../p.png", "Three"]);

    let rich: Vec<&str> = meta.rich_links.iter().map(|l| l.link.as_str()).collect();
    assert_eq!(rich, ["One", "Two B.md#H", "Three"]);
    let two = &meta.rich_links[1];
    assert_eq!(two.original, "[two](Two%20B.md#H)");
    assert_eq!(two.display_text, "two");
    // UTF-16 offsets: `é` is one unit here and two bytes in UTF-8.
    assert_eq!(
        (two.position.start.offset, two.position.end.offset),
        (10, 29)
    );
    assert_eq!(meta.embeds[0].link, "../p.png");
}

#[test]
fn nested_images_do_not_multiply_the_text() {
    let n = 20_000;
    let md = format!("{}x{}", "![".repeat(n), "](a.png)".repeat(n));
    let meta = parse_one(&md);
    let kept: usize = meta.embeds.iter().map(|e| e.original.len()).sum();
    assert!(kept <= 8 * md.len(), "{kept} bytes from {}", md.len());
}

#[test]
fn markdown_links_index_in_linear_time() {
    let time = |n: usize| {
        // One line, with an image inside each link: the order that would send
        // the column counter back to the line start every time.
        let md = "[![i](c.png)](B.md) ".repeat(n);
        let start = std::time::Instant::now();
        assert_eq!(parse_one(&md).links.len(), 2 * n);
        start.elapsed().as_secs_f64()
    };
    time(2_000);
    let (small, large) = (time(10_000), time(40_000));
    // Four times the text: about 4x when linear, 16x when quadratic.
    assert!(large < small * 10.0 + 0.05, "{small:.3}s -> {large:.3}s");
}
