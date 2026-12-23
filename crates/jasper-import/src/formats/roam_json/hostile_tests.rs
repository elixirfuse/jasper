//! Hostile-input regressions for the Roam importer: an export is
//! untrusted, so titles, timestamps, references and nesting must neither
//! escape the output folder, panic, nor run unbounded.

use super::*;
use crate::model::SourceEntry;
use crate::vault::MemoryVaultWriter;
use serde_json::json;

fn import(pages: &[Value]) -> (MemoryVaultWriter, ImportContext) {
    let bytes = serde_json::to_string(&pages).expect("serializable");
    let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "G.json",
        bytes.into_bytes(),
    ))]);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    RoamJsonImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .expect("import succeeds");
    (vault, ctx)
}

fn paths(vault: &MemoryVaultWriter) -> Vec<String> {
    vault.snapshot().into_iter().map(|(path, _)| path).collect()
}

#[test]
fn traversal_titles_stay_inside_the_graph_folder() {
    let titles = [
        "../../escape",
        "a/../../../b",
        "..",
        "/abs/path",
        "x/./y",
        "a%2F..%2F..%2Fz",
        "C:/Windows/evil",
    ];
    let pages: Vec<Value> = titles
        .iter()
        .map(|t| json!({ "title": t, "children": [{ "string": "body" }] }))
        .collect();
    let (vault, _) = import(&pages);
    for path in paths(&vault) {
        assert!(path.starts_with("Roam/"), "{path}");
        assert!(
            !path
                .split('/')
                .any(|seg| seg == ".." || seg == "." || seg.is_empty()),
            "{path}"
        );
    }
}

#[test]
fn case_colliding_titles_get_distinct_notes() {
    let (vault, ctx) = import(&[
        json!({ "title": "Note", "children": [{ "string": "first" }] }),
        json!({ "title": "note", "children": [{ "string": "second" }] }),
    ]);
    let notes: Vec<String> = paths(&vault)
        .into_iter()
        .filter(|p| p.ends_with(".md"))
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(ctx.stats().notes, 2);
}

#[test]
fn extreme_timestamps_do_not_panic() {
    let (vault, _) = import(&[
        json!({ "title": "Max", "create-time": i64::MAX, "edit-time": i64::MIN,
                "children": [{ "string": "x" }] }),
        json!({ "title": "Neg", "create-time": -1, "edit-time": 1e30,
                "children": [{ "string": "y" }] }),
    ]);
    assert!(paths(&vault).iter().any(|p| p.ends_with("Max.md")));
}

#[test]
fn self_and_mutual_references_and_embeds_terminate() {
    let (vault, _) = import(&[
        json!({ "title": "A", "children": [
            { "string": "((aaaaaaaaa)) {{embed: ((bbbbbbbbb))}} {{[[embed]]: [[B]]}}", "uid": "aaaaaaaaa" },
        ]}),
        json!({ "title": "B", "children": [
            { "string": "((bbbbbbbbb)) ((aaaaaaaaa)) {{embed: [[A]]}}", "uid": "bbbbbbbbb" },
        ]}),
    ]);
    let a = String::from_utf8(vault.read_file("Roam/G/A.md").unwrap()).unwrap();
    assert!(a.contains("![[A#^aaaaaaaaa]]"), "{a}");
    assert!(a.contains("![[B#^bbbbbbbbb]]"), "{a}");
}

#[test]
fn many_references_convert_in_linear_time() {
    // One block mentioning another 20,000 times, and 2,000 pages: the
    // conversion must not go quadratic over blocks or references.
    let refs = "((targetblk)) ".repeat(20_000);
    let mut pages = vec![json!({ "title": "T", "children": [
        { "string": "target", "uid": "targetblk" },
        { "string": refs },
    ]})];
    for i in 0..2_000 {
        pages.push(json!({ "title": format!("P{i}"), "children": [
            { "string": "see ((targetblk))", "uid": format!("blk{i:06}") },
        ]}));
    }
    let started = std::time::Instant::now();
    let (_, ctx) = import(&pages);
    assert_eq!(ctx.stats().notes, 2_001);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(10),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn deeply_nested_json_is_rejected_not_overflowed() {
    // serde_json's recursion limit (128) bounds block nesting; a deeper
    // export is reported as not-Roam rather than aborting the process.
    let mut block = json!({ "string": "leaf" });
    for _ in 0..60 {
        block = json!({ "string": "x", "children": [block] });
    }
    let (vault, ctx) = import(&[json!({ "title": "Deep", "children": [block] })]);
    assert!(paths(&vault).iter().any(|p| p.ends_with("Deep.md")));
    assert_eq!(ctx.stats().notes, 1);

    let deep = format!(
        "[{}{}]",
        "{\"children\":[".repeat(5_000),
        "]}".repeat(5_000)
    );
    let source = SourceRoot::new(vec![SourceEntry::File(SourceFile::from_bytes(
        "Deep.json",
        deep.into_bytes(),
    ))]);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let ctx = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            RoamJsonImporter
                .import(&ctx, &source, &ImportOptions::default(), &vault)
                .expect("import succeeds");
            ctx
        })
        .unwrap()
        .join()
        .unwrap();
    // The report names the real reason, not "not a Roam export".
    let log = format!("{:?}", ctx.log());
    assert!(log.contains("nests blocks deeper"), "{log}");
}

#[test]
fn multibyte_text_around_markup_does_not_panic() {
    let strings = [
        "日本語((abc))語",
        "😀{{embed: ((x😀))}}😀",
        "[[😀]] #😀 #[[😀]] **😀** __😀__ ^^😀^^ ~~😀~~",
        "{{[[TODO]]}}😀 {{query: {and: [[😀]]}}}",
        "[😀](((abcdefghi))) attr😀:: value",
        "`😀` ```😀```",
        "{{😀",
        "((",
        "[[",
        "😀::",
    ];
    let pages: Vec<Value> = vec![json!({ "title": "U", "children": strings
        .iter()
        .map(|s| json!({ "string": s, "uid": "abcdefghi" }))
        .collect::<Vec<_>>() })];
    let (vault, _) = import(&pages);
    assert!(paths(&vault).iter().any(|p| p.ends_with("U.md")));
}

/// Deterministic token soup of Roam markup next to multi-byte characters.
fn soup(seed: &mut u64, len: usize) -> String {
    const TOKENS: &[&str] = &[
        "((",
        "))",
        "[[",
        "]]",
        "{{",
        "}}",
        "[",
        "]",
        "(",
        ")",
        "#",
        "#[[",
        "::",
        "embed",
        "embed-path",
        ": ",
        "[[embed]]",
        "{{[[TODO]]}}",
        "{{[[DONE]]}}",
        "__",
        "^^",
        "**",
        "~~",
        "`",
        "```",
        "\n",
        "😀",
        "日本",
        "é",
        "/",
        ".",
        "|",
        "query",
        "{and: ",
        "{or: ",
        "{not: ",
        "{between: ",
        "video",
        "youtube",
        "https://youtu.be/x",
        "https://twitter.com/u/status/1?s=2",
        "audio",
        "pdf",
        "iframe",
        "[[>]]",
        ":hiccup ",
        ":hr",
        "abcdefghi",
        "January 1st, 2024",
        "February 30th, 2024",
        "{{[[table]]}}",
        "![](",
        "x.png",
        "> ",
        "-",
        " ",
        "a",
        "\\",
        "\"",
        "\t",
        "[[[[",
        "]]]]",
        "{{{{",
        "}}}}",
        "(((",
        ")))",
        "[x](((abcdefghi)))",
        "#.style",
        "[[.dotted]]",
    ];
    let mut out = String::new();
    for _ in 0..len {
        *seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        out.push_str(TOKENS[(*seed >> 33) as usize % TOKENS.len()]);
    }
    out
}

#[test]
fn token_soup_graphs_import_without_panicking() {
    let mut seed = 0x0bad_5eed_u64;
    for _ in 0..40 {
        let mut pages = Vec::new();
        for i in 0..5 {
            let children: Vec<Value> = (0..6)
                .map(|j| {
                    json!({ "string": soup(&mut seed, 40), "uid": format!("abcdefg{i}{j}"),
                            "heading": j % 5,
                            "children": [{ "string": soup(&mut seed, 20) }] })
                })
                .collect();
            pages.push(json!({ "title": soup(&mut seed, 3), "children": children }));
        }
        let (vault, _) = import(&pages);
        for path in paths(&vault) {
            assert!(path.starts_with("Roam/"), "{path}");
            assert!(!path.split('/').any(|seg| seg == ".."), "{path}");
        }
    }
}

#[test]
fn deeply_nested_query_groups_do_not_overflow_the_stack() {
    use super::queries::convert_roam_queries;
    // Each nested `{and: ...}` group recursed once (and re-scanned its
    // body for the matching brace); 30,000 of them aborted the process.
    let depth = 30_000usize;
    let text = format!(
        "{{{{query: {}[[x]]{}}}}}",
        "{and: ".repeat(depth),
        "}".repeat(depth)
    );
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let started = std::time::Instant::now();
            let out = convert_roam_queries(&text, false);
            assert!(out.contains("[[x]]"));
            assert!(
                started.elapsed() < std::time::Duration::from_secs(3),
                "took {:?}",
                started.elapsed()
            );
        })
        .unwrap()
        .join()
        .unwrap();
    // Shallow nesting still translates.
    assert_eq!(
        convert_roam_queries("{{query: {and: [[a]] {or: [[b]] [[c]]}}}}", false),
        "```query\nblock:([[a]] ([[b]] OR [[c]]))\n```"
    );
}

/// Import one page holding one block; returns the page's note body.
fn import_block(body: &str) -> String {
    let (vault, _) = import(&[json!({ "title": "T", "children": [
        { "string": body, "uid": "abcdefghi" },
    ]})]);
    vault
        .snapshot()
        .into_iter()
        .find(|(path, _)| path.ends_with("/T.md"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .expect("page written")
}

#[test]
fn many_openers_import_in_linear_time() {
    // Each unclosed opener (or each opener sharing one far closer)
    // rescanned the rest of the block: `{{embed: ((` x 20,000 took 2.6 s
    // and `{{query: {and: ` 3.2 s in a release build.
    for (opener, closer) in [
        ("[[", ""),
        ("{{", ""),
        ("{{[[", ""),
        ("{{embed: ((", ""),
        ("{{embed: ((", "))}}"),
        ("{{embed: [[", "]]}}"),
        ("{{query: {and: ", ""),
        ("{{video: ", ""),
        ("[x]([[", ""),
        ("[x]([[", "]])"),
        ("#[[", ""),
        ("[[.", ""),
        ("[[a|", ""),
        // Nested titles, emphasis protection and the player scan.
        ("[[x[[a]] ", ""),
        ("__[[", ""),
        ("](", ""),
        ("](", ")"),
        ("__https://e.com/a__", ""),
        ("{{video: https://", ""),
        ("((-", ""),
    ] {
        let body = opener.repeat(20_000) + closer;
        let started = std::time::Instant::now();
        import_block(&body);
        assert!(
            started.elapsed() < std::time::Duration::from_secs(5),
            "{opener:?}..{closer:?} took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn deeply_nested_bracket_titles_import_in_linear_time() {
    let n = 20_000;
    let body = "[[x[[a]] ".repeat(n) + &"]]".repeat(n);
    let started = std::time::Instant::now();
    import_block(&body);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn memoized_scanners_still_match_after_hostile_prefixes() {
    let out = import_block(&("{{".repeat(500) + " {{video: https://youtu.be/x}}"));
    assert!(out.contains("![](https://youtu.be/x)"), "{out}");
    let out = import_block(&("[x ".repeat(500) + " [alias]([[Target]])"));
    assert!(out.contains("|alias]]"), "{out}");
    let out = import_block(&("((".repeat(500) + " {{embed: [[Other]]}}"));
    assert!(out.contains("Other"), "{out}");
}

#[test]
fn huge_heading_level_is_clamped() {
    let (vault, _) = import(&[json!({
        "title": "H",
        "children": [{ "string": "title", "uid": "abcdefghi", "heading": i64::MAX }]
    })]);
    let body = vault
        .snapshot()
        .into_iter()
        .find(|(path, _)| path.ends_with("/H.md"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .expect("page written");
    assert!(body.contains("###### title"), "{body}");
    assert!(body.len() < 256, "unexpectedly large body: {}", body.len());
}

#[test]
fn multibyte_media_and_query_blocks_do_not_panic() {
    let _ = import_block("{{video:\u{00a0}https://\u{1f600}\u{00a0}}}");
    let _ = super::queries::convert_roam_queries("{{query: }\u{1f600}}", false);
}
