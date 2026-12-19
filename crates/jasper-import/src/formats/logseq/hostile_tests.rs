//! Hostile-input regressions for the Logseq importer: inputs a synced or
//! attacker-written graph can carry that must neither abort the process
//! (stack overflow) nor run unbounded.

use super::block_ids::{resolve_block_refs, BlockRefTarget};
use super::de_outline::de_outline;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Run `f` on a thread with a 2 MiB stack (the `std::thread::spawn`
/// default, which is what an FFI worker thread gets), so a stack overflow
/// shows up here rather than being hidden by a larger main-thread stack.
fn on_small_stack<F: FnOnce() + Send + 'static>(f: F) {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn deeply_nested_outline_does_not_overflow_the_stack() {
    // Each bullet is indented one space deeper than the last, so the
    // outline is one chain 4,000 levels deep (8 MB of input).
    let depth = 4_000usize;
    let mut content = String::new();
    for level in 0..depth {
        content.push_str(&" ".repeat(level));
        content.push_str("- x\n");
    }
    on_small_stack(move || {
        let out = de_outline(&content);
        // Every block's text survives, even past the nesting cap.
        assert_eq!(out.matches('x').count(), depth);
    });
}

#[test]
fn block_ref_fan_out_stays_bounded() {
    // Each block's text references the next block 60 times, five levels
    // deep. The display text of `((a))` used to expand every reference at
    // every level (60^4 expansions) although only its first 100
    // characters are ever kept.
    let fan_out = 60usize;
    let names = ["a", "b", "c", "d", "e"];
    let mut index = HashMap::new();
    for (level, name) in names.iter().enumerate() {
        let text = match names.get(level + 1) {
            Some(next) => format!("(({next})) ").repeat(fan_out),
            None => "leaf".to_string(),
        };
        index.insert(
            name.to_string(),
            BlockRefTarget {
                page: "P".to_string(),
                short_id: name.to_string(),
                text,
            },
        );
    }
    let started = Instant::now();
    let out = resolve_block_refs("see ((a))", &index);
    assert!(out.starts_with("see [[P#^a"), "{out}");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn self_and_mutual_block_refs_terminate() {
    let mut index = HashMap::new();
    for (name, text) in [("a", "((a)) and ((b))"), ("b", "((a)) {{embed ((b))}}")] {
        index.insert(
            name.to_string(),
            BlockRefTarget {
                page: "P".to_string(),
                short_id: name.to_string(),
                text: text.to_string(),
            },
        );
    }
    let out = resolve_block_refs("((a)) ((b)) {{embed ((a))}}", &index);
    assert!(out.contains("[[P#^a"), "{out}");
    assert!(out.contains("![[P#^a]]"), "{out}");
}

/// Deterministic token soup: Logseq markup pieces glued with multi-byte
/// characters, so every scanner sees markup next to a non-ASCII byte.
fn soup(seed: &mut u64, len: usize) -> String {
    const TOKENS: &[&str] = &[
        "- ",
        "\t",
        "  ",
        "\n",
        "((",
        "))",
        "[[",
        "]]",
        "{{embed ",
        "}}",
        "{{",
        "#",
        "#[[",
        "::",
        "id:: ",
        "title:: ",
        "alias:: ",
        "tags:: ",
        "TODO ",
        "DONE ",
        "NOW ",
        "LATER ",
        "SCHEDULED: <",
        ">",
        "DEADLINE: <",
        "`",
        "```",
        "~~~",
        "#+BEGIN_QUOTE",
        "#+END_QUOTE",
        "#+BEGIN_SRC",
        "#+END_SRC",
        "^^",
        "==",
        "**",
        "__",
        "~~",
        "![",
        "](",
        ")",
        "(",
        "../assets/",
        ".png",
        "{{query ",
        "(and ",
        "{{video ",
        "{{cloze ",
        "collapsed:: true",
        "1. ",
        "😀",
        "日本",
        "é",
        "\u{200d}",
        "%2F",
        "___",
        "/",
        ".",
        "|",
        "[",
        "]",
        "Jan 1st, 2024",
        "2024-01-01",
        "<",
        ":LOGBOOK:",
        ":END:",
        "CLOCK: [",
        "#+",
        "> ",
        "---",
        "6f2c1a3b-0000-4000-8000-000000000000",
        "a",
        " ",
        "\\",
        "\"",
        "'",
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
    use crate::formats::FormatImporter;
    use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
    use crate::options::ImportOptions;
    use crate::vault::MemoryVaultWriter;

    let mut seed = 0x5eed_u64;
    for round in 0..40 {
        let mut pages = Vec::new();
        let mut journals = Vec::new();
        for i in 0..6 {
            let name = format!(
                "{}{i}.md",
                soup(&mut seed, 3).replace(['\n', '/', '\\'], "")
            );
            pages.push(SourceEntry::File(SourceFile::from_bytes(
                name,
                soup(&mut seed, 120).into_bytes(),
            )));
        }
        journals.push(SourceEntry::File(SourceFile::from_bytes(
            "2024_01_01.md",
            soup(&mut seed, 120).into_bytes(),
        )));
        let graph = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
            "G",
            "G",
            vec![
                SourceEntry::Folder(SourceFolder::new("pages", "G/pages", pages)),
                SourceEntry::Folder(SourceFolder::new("journals", "G/journals", journals)),
            ],
        ))]);
        let mut opts = ImportOptions {
            output_folder: "Logseq".to_string(),
            ..Default::default()
        };
        if round % 2 == 1 {
            opts.format_options.insert(
                "logseq".to_string(),
                serde_json::json!({ "flattenOutlines": true, "useDailyNotes": false }),
            );
        }
        let vault = MemoryVaultWriter::new();
        let ctx = crate::context::ImportContext::new();
        super::LogseqImporter
            .import(&ctx, &graph, &opts, &vault)
            .expect("import does not fail fatally");
        for (path, _) in vault.snapshot() {
            assert!(
                !path.split('/').any(|seg| seg == ".." || seg.is_empty()),
                "{path}"
            );
        }
    }
}

#[test]
fn traversal_page_names_and_titles_stay_inside_the_output_folder() {
    use crate::formats::FormatImporter;
    use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
    use crate::options::ImportOptions;
    use crate::vault::MemoryVaultWriter;

    let page = |name: &str, body: &str| {
        SourceEntry::File(SourceFile::from_bytes(name, body.as_bytes().to_vec()))
    };
    let pages = vec![
        page("..%2F..%2Fescape.md", "- a"),
        page("a___..___..___b.md", "- b"),
        page("%2E%2E.md", "- c"),
        page("x.md", "title:: ../../../titled\n\n- d"),
        page(
            "y.md",
            "title:: a/../../b\nalias:: ../../z\n\n- e [[../../q]] [[a/../../b]]",
        ),
        page("z.md", "title:: /abs/olute\n\n- f"),
        page("CON.md", "- g"),
        page("😀%2F日本.md", "- h"),
    ];
    let graph = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "G",
        "G",
        vec![SourceEntry::Folder(SourceFolder::new(
            "pages", "G/pages", pages,
        ))],
    ))]);
    let opts = ImportOptions {
        output_folder: "Logseq".to_string(),
        ..Default::default()
    };
    let vault = MemoryVaultWriter::new();
    let ctx = crate::context::ImportContext::new();
    super::LogseqImporter
        .import(&ctx, &graph, &opts, &vault)
        .expect("import does not fail fatally");
    let paths: Vec<String> = vault.snapshot().into_iter().map(|(p, _)| p).collect();
    for path in &paths {
        assert!(path.starts_with("Logseq/"), "{path}");
        assert!(
            !path
                .split('/')
                .any(|seg| seg == ".." || seg == "." || seg.is_empty()),
            "{path}"
        );
    }
    // No page was dropped by a collision between the normalized names.
    assert_eq!(ctx.stats().notes, 8, "{paths:?}");
}

#[test]
fn deeply_nested_org_blocks_do_not_overflow_the_stack() {
    use super::blocks::{convert_org_blocks, ConvertOrgBlocksOptions};
    // Each nested `#+BEGIN_` recursed once: 20,000 of them (560 KB)
    // aborted the process.
    let depth = 20_000usize;
    let content = "#+BEGIN_QUOTE\n".repeat(depth) + "x\n" + &"#+END_QUOTE\n".repeat(depth);
    on_small_stack(move || {
        let out = convert_org_blocks(
            &content,
            &ConvertOrgBlocksOptions {
                drop_queries: false,
            },
        );
        assert!(out.contains('x'));
    });
}

#[test]
fn unclosed_org_blocks_convert_in_linear_time() {
    use super::blocks::{convert_org_blocks, ConvertOrgBlocksOptions};
    // Every unclosed `#+BEGIN_` scanned to the end of the note for its
    // `#+END_`: 20,000 of them took 18 s in a release build.
    let opts = ConvertOrgBlocksOptions {
        drop_queries: false,
    };
    for opener in ["#+BEGIN_QUOTE\n", "#+BEGIN_SRC\n", "- #+BEGIN_NOTE\n"] {
        let content = opener.repeat(20_000);
        let started = Instant::now();
        let out = convert_org_blocks(&content, &opts);
        assert_eq!(out, content, "unclosed blocks stay as written");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{opener:?} took {:?}",
            started.elapsed()
        );
    }
    // Balanced blocks after many unclosed ones still convert.
    let content = "#+BEGIN_QUOTE\n".repeat(3) + "#+BEGIN_QUOTE\nq\n#+END_QUOTE";
    let out = convert_org_blocks(&content, &opts);
    assert!(out.ends_with("> q"), "{out}");
}

#[test]
fn unclosed_block_refs_resolve_in_linear_time() {
    // Each `((` searched the rest of the note for `))`.
    let index = HashMap::new();
    for opener in ["((", "{{embed (("] {
        let content = opener.repeat(100_000);
        let started = Instant::now();
        assert_eq!(resolve_block_refs(&content, &index), content);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "{opener:?} took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn many_resolved_block_refs_resolve_in_linear_time() {
    let mut index = HashMap::new();
    index.insert(
        "u".to_string(),
        BlockRefTarget {
            page: "P".to_string(),
            short_id: "u".to_string(),
            text: "target".to_string(),
        },
    );
    for one in ["((u)) ", "[x](((u))) ", "{{embed [[p]]}} "] {
        let content = one.repeat(50_000);
        let started = Instant::now();
        let out = resolve_block_refs(&content, &index);
        assert!(!out.contains("((u))"), "{one:?}");
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{one:?} took {:?}",
            started.elapsed()
        );
    }
}

/// Import one page through the real importer; returns its note body.
fn import_page(body: &str) -> String {
    use crate::context::ImportContext;
    use crate::formats::FormatImporter;
    use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
    use crate::options::ImportOptions;
    use crate::vault::MemoryVaultWriter;
    let src = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "G",
        "G",
        vec![SourceEntry::Folder(SourceFolder::new(
            "pages",
            "pages",
            vec![SourceEntry::File(SourceFile::from_bytes(
                "p.md",
                format!("- {body}\n").into_bytes(),
            ))],
        ))],
    ))]);
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    super::LogseqImporter
        .import(&ctx, &src, &ImportOptions::default(), &vault)
        .expect("import succeeds");
    vault
        .snapshot()
        .into_iter()
        .find(|(path, _)| path.ends_with("p.md"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .expect("page written")
}

#[test]
fn unicode_lowercasing_does_not_misalign_offsets() {
    // `İ` lowercases to two chars (3 bytes for 2), so offsets taken from a
    // Unicode-lowercased copy sliced the original mid-character and
    // panicked the whole import.
    for body in [
        "İ{{query b}}",
        "İ{{video https://e.com/v.mp4}}",
        "İ{{cloze kept}}",
        "İ {{embed ((x))}}",
        "İİ #+BEGIN_QUOTE\nq\n#+END_QUOTE",
    ] {
        import_page(body);
    }
    assert!(import_page("İ {{cloze kept}}").contains("kept"));
    assert!(import_page("İ {{video https://e.com/v.mp4}}").contains("![](https://e.com/v.mp4)"));
}

#[test]
fn many_openers_sharing_one_far_closer_import_in_linear_time() {
    // Each opener searched (and parsed) up to the one closer at the end:
    // `[x]([[` x 20,000 took 10 s in a release build.
    for (opener, closer) in [
        ("[[", "]]"),
        ("[[a|", "]]"),
        ("#[[", "]]"),
        ("((", "))"),
        ("{{embed ((", "))"),
        ("[x]([[", "]])"),
        ("[x](", ""),
        ("[", "]"),
        ("![", "](x)"),
        ("{{query ", "}}"),
        ("{{video ", "}}"),
    ] {
        let body = opener.repeat(20_000) + closer;
        let started = Instant::now();
        import_page(&body);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{opener:?}..{closer:?} took {:?}",
            started.elapsed()
        );
    }
}

#[test]
fn asset_and_date_links_still_convert_after_hostile_prefixes() {
    let body = "[x] ".repeat(1_000) + " ![img](../assets/a.png) [[Jan 15th, 2024]]";
    let out = super::assets::convert_asset_links(&body, None).content;
    assert!(out.ends_with("![[a.png]] [[Jan 15th, 2024]]"), "{out}");
    let out = import_page(&body);
    assert!(out.contains("[[2024-01-15]]"), "{out}");
}

#[test]
fn unicode_paths_config_escapes_and_schedule_prefixes_do_not_panic() {
    use crate::context::ImportContext;
    use crate::formats::FormatImporter;
    use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
    use crate::options::ImportOptions;
    use crate::vault::MemoryVaultWriter;

    // Pages directory containing 'İ' whose lowercase expands from 2 to 3 bytes.
    let src = SourceRoot::new(vec![SourceEntry::Folder(SourceFolder::new(
        "G",
        "G",
        vec![
            SourceEntry::Folder(SourceFolder::new(
                "logseq",
                "logseq",
                vec![SourceEntry::File(SourceFile::from_bytes(
                    "config.edn",
                    b"{:pages-directory \"\xc4\xb0pages\" :ignored \"\\u0\xf0\x9f\x98\x80\" :esc \"\\\xc3\xa9\"}".to_vec(),
                ))],
            )),
            SourceEntry::Folder(SourceFolder::new(
                "İpages",
                "İpages",
                vec![SourceEntry::File(SourceFile::from_bytes(
                    "p.md",
                    "- SCHEDULED: <ééé>\n".as_bytes().to_vec(),
                ))],
            )),
        ],
    ))]);
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    super::LogseqImporter
        .import(&ctx, &src, &ImportOptions::default(), &vault)
        .expect("import succeeds");

    // Also exercise EDN string parsing directly for both hostile escapes.
    let _ = super::config::parse_logseq_config("{:pages-directory \"\\u0😀\" :note \"\\é\"}");
    // And bare horizontal rule body must not panic on frontmatter check.
    assert!(!super::is_frontmatter_block("---"));
}
