//! Hostile-input regression tests for the HTML importer: panics on
//! malformed links and work that must stay near-linear in the input.

use super::links::{finalize_links, percent_decode, LinkContext};
use super::*;
use crate::model::SourceEntry;
use crate::vault::MemoryVaultWriter;
use std::time::{Duration, Instant};

fn file(name: &str, bytes: Vec<u8>) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(name, bytes))
}

fn import(entries: Vec<SourceEntry>, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    HtmlImporter
        .import(&ctx, &SourceRoot::new(entries), opts, &vault)
        .expect("import runs");
    (ctx, vault)
}

fn assert_fast(started: Instant, limit_secs: u64) {
    assert!(
        started.elapsed() < Duration::from_secs(limit_secs),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn percent_escape_before_a_multibyte_char_does_not_panic() {
    // `%a` followed by a two-byte char: the two "hex digits" straddled a
    // char boundary and the str slice panicked.
    assert_eq!(percent_decode("%a\u{e9}"), "%a\u{e9}");
    assert_eq!(percent_decode("x%\u{e9}"), "x%\u{e9}");
    assert_eq!(percent_decode("%41%e2%82%ac"), "A\u{20ac}");
}

#[test]
fn a_link_with_a_broken_escape_before_a_multibyte_char_imports() {
    let html = "<html><body><p><a href=\"%a\u{e9}.html\">x</a></p></body></html>";
    let (_, vault) = import(
        vec![file("p.html", html.as_bytes().to_vec())],
        &ImportOptions::default(),
    );
    assert!(vault.exists("HTML import/p.md"));
}

type Targets = HashMap<String, links::LinkTarget>;

fn empty_maps() -> (HashMap<String, String>, Targets, Targets, Targets) {
    Default::default()
}

#[test]
fn a_long_run_of_open_brackets_rewrites_in_linear_time() {
    // Every `[` rescanned the rest of the line for its `]`.
    let (headings, pages, by_tree, by_vault) = empty_maps();
    let cx = LinkContext {
        page_dir: "",
        page_root: "",
        headings: &headings,
        pages: &pages,
        attachments_by_tree: &by_tree,
        attachments_by_vault: &by_vault,
    };
    for line in [
        "[".repeat(200_000),
        format!("{}]", "[".repeat(200_000)),
        format!("{}](x", "[".repeat(200_000)),
        "[![](x)".repeat(10_000),
        format!("[{}", "![](x)".repeat(10_000)),
        format!("[{}", "![".repeat(100_000)),
    ] {
        let started = Instant::now();
        let out = finalize_links(&line, &cx);
        assert_fast(started, 2);
        assert_eq!(out, line);
    }
}

#[test]
fn brackets_still_rewrite_links_after_the_fast_path() {
    let (headings, mut pages, by_tree, by_vault) = empty_maps();
    pages.insert(
        "b.html".into(),
        links::LinkTarget::page("HTML import/b.md", "b".into(), HashMap::new()),
    );
    let cx = LinkContext {
        page_dir: "",
        page_root: "",
        headings: &headings,
        pages: &pages,
        attachments_by_tree: &by_tree,
        attachments_by_vault: &by_vault,
    };
    assert_eq!(
        finalize_links("[[x [see](b.html) [y](b.html) `[z](b.html)`", &cx),
        // Link text runs from the first `[` (output pinned before the
        // memoized scan landed).
        "[[b|[x [see]] [[b|y]] `[z](b.html)`"
    );
    assert_eq!(
        finalize_links("[a](<b.html>) [c](b.html \"t\")", &cx),
        "[[b|a]] [[b|c]]"
    );
    assert_eq!(finalize_links("[a\\](b.html)", &cx), "[a\\](b.html)");
}

#[test]
fn many_source_files_index_in_reasonable_time() {
    // Each indexed file scanned every earlier one for a path clash.
    let mut entries: Vec<SourceEntry> = (0..60_000)
        .map(|i| file(&format!("f{i}.bin"), vec![0]))
        .collect();
    entries.push(file("p.html", b"<p>hi</p>".to_vec()));
    let started = Instant::now();
    let (_, vault) = import(entries, &ImportOptions::default());
    assert_fast(started, 15);
    assert!(vault.exists("HTML import/p.md"));
}

#[test]
fn a_media_source_referenced_many_times_is_read_and_written_once() {
    // Every reference re-read, re-compared, and re-resolved the same
    // source bytes.
    let image = vec![7u8; 2_000_000];
    let html = format!(
        "<html><body>{}</body></html>",
        "<img src=\"a.png\">".repeat(5_000)
    );
    let started = Instant::now();
    let (_, vault) = import(
        vec![file("a.png", image), file("p.html", html.into_bytes())],
        &ImportOptions::default(),
    );
    assert_fast(started, 15);
    let body = String::from_utf8(vault.read_file("HTML import/p.md").unwrap()).unwrap();
    assert_eq!(
        body.matches("![[a.png]]").count(),
        5_000,
        "{}",
        &body[..200]
    );
}

#[test]
fn many_pages_with_one_title_plan_and_write_in_reasonable_time() {
    // Each page probed `Same 1`, `Same 2`... from the start, both when
    // planning and in the shared base's sibling search.
    let entries: Vec<SourceEntry> = (0..10_000)
        .map(|i| {
            file(
                &format!("p{i}.html"),
                b"<html><head><title>Same</title></head><body>x</body></html>".to_vec(),
            )
        })
        .collect();
    let started = Instant::now();
    let (_, vault) = import(entries, &ImportOptions::default());
    assert_fast(started, 30);
    assert!(vault.exists("HTML import/Same.md"));
    assert!(vault.exists("HTML import/Same 9999.md"));
}

#[test]
fn a_deeply_nested_page_does_not_overflow_the_stack() {
    // html5ever nests 100k spans in linear time; every DOM pass after the
    // parse recursed once per level and aborted the process.
    let depth = 100_000;
    let html = format!(
        "<html><body><p>top</p>{}deep{}</body></html>",
        "<span>".repeat(depth),
        "</span>".repeat(depth)
    );
    let md = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let (_, vault) = import(
                vec![file("Deep.html", html.into_bytes())],
                &ImportOptions::default(),
            );
            vault
                .snapshot()
                .into_iter()
                .find(|(p, _)| p.ends_with("Deep.md"))
                .map(|(_, b)| String::from_utf8(b).unwrap())
                .unwrap_or_default()
        })
        .unwrap()
        .join()
        .expect("no stack overflow");
    assert!(md.contains("top"), "{md}");
}

#[test]
fn huge_heading_text_and_many_anchor_links_do_not_amplify_memory() {
    let huge = "H".repeat(100_000);
    let links = "<a href=\"#x\">go</a> ".repeat(1_000);
    let html = format!(
        "<html><head><title>Anchors</title></head><body><h1 id=\"x\">{huge}</h1><p>{links}</p></body></html>"
    );
    let (_, vault) = import(
        vec![file("Anchors.html", html.into_bytes())],
        &ImportOptions::default(),
    );
    let body = String::from_utf8(vault.read_file("HTML import/Anchors.md").unwrap()).unwrap();
    // Each stored heading anchor is capped at MAX_HEADING_TEXT_BYTES (4 KiB),
    // so 1,000 links to a 100 KiB heading stay well under 5 MiB instead of 100 MiB.
    assert!(
        body.len() < 5 * 1024 * 1024,
        "body blew up to {} bytes",
        body.len()
    );
}

#[test]
fn huge_title_with_many_empty_divs_runs_fast() {
    let title = "word ".repeat(20_000);
    let divs = "<div></div>".repeat(20_000);
    let html =
        format!("<html><head><title>{title}</title></head><body>{divs}<p>ok</p></body></html>");
    let started = Instant::now();
    let (_, vault) = import(
        vec![file("Title.html", html.into_bytes())],
        &ImportOptions::default(),
    );
    assert_fast(started, 5);
    assert!(vault.snapshot().iter().any(|(p, _)| p.ends_with(".md")));
}
