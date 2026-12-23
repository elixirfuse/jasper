use crate::buffer::TextBuffer;
use crate::security::LinkDisposition;

use super::{parse_document, parse_inlines, BlockKind, InlineSpan};

#[test]
fn skips_frontmatter_including_dot_terminator_and_isolates_code_fences() {
    let src = "\u{feff}---\ntags: #hidden\nlink: [[Hidden]]\n...\n# Title\n```rust\nlet x = \"#not_a_tag [[NoLink]]\";\n```\nSee [[Target|Alias]] #real";
    let buf = TextBuffer::from_str_checked(src).unwrap();
    let ir = parse_document(&buf);
    assert_eq!(ir.frontmatter_lines, 4);
    assert!(matches!(
        ir.blocks[0].kind,
        BlockKind::Heading { level: 1, .. }
    ));
    assert!(matches!(ir.blocks[1].kind, BlockKind::CodeFence { .. }));
    if let BlockKind::Paragraph { spans } = &ir.blocks[2].kind {
        assert!(spans.contains(&InlineSpan::Wikilink {
            target: "Target".to_string(),
            alias: Some("Alias".to_string()),
        }));
        assert!(spans.contains(&InlineSpan::Tag("#real".to_string())));
    } else {
        panic!("expected paragraph block");
    }
}

#[test]
fn unclosed_code_fence_does_not_swallow_document() {
    let src = "```rust\n# Still Heading\n[[StillLink]]";
    let buf = TextBuffer::from_str_checked(src).unwrap();
    let ir = parse_document(&buf);
    assert!(matches!(ir.blocks[0].kind, BlockKind::Paragraph { .. }));
    assert!(matches!(
        ir.blocks[1].kind,
        BlockKind::Heading { level: 1, .. }
    ));
    assert!(matches!(ir.blocks[2].kind, BlockKind::Paragraph { .. }));
}

#[test]
fn blocks_javascript_links_and_parses_formatted_callouts() {
    let src = "> [!warning] Care\n> Line with **bold** and [[Ref]]\n[click](javascript:alert(1))";
    let buf = TextBuffer::from_str_checked(src).unwrap();
    let ir = parse_document(&buf);
    if let BlockKind::Callout { lines, .. } = &ir.blocks[0].kind {
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains(&InlineSpan::Strong("bold".to_string())));
        assert!(lines[0].contains(&InlineSpan::Wikilink {
            target: "Ref".to_string(),
            alias: None
        }));
    } else {
        panic!("expected callout");
    }
    if let BlockKind::Paragraph { spans } = &ir.blocks[1].kind {
        assert!(matches!(
            &spans[0],
            InlineSpan::Link {
                disposition: LinkDisposition::Blocked { .. },
                ..
            }
        ));
    } else {
        panic!("expected paragraph");
    }
}

#[test]
fn callout_fold_markers_are_not_part_of_the_title() {
    for (src, expected) in [
        ("> [!faq]- Title", "Title"),
        ("> [!faq]+ Title", "Title"),
        ("> [!note]+", "note"),
        ("> [!note] - x", "- x"),
    ] {
        let buf = TextBuffer::from_str_checked(src).unwrap();
        match &parse_document(&buf).blocks[0].kind {
            BlockKind::Callout { title, .. } => assert_eq!(title, expected, "{src}"),
            other => panic!("{src}: {other:?}"),
        }
    }
}

#[test]
fn plus_bullets_and_parenthesized_numbers_are_lists() {
    let buf = TextBuffer::from_str_checked("+ one\n+ two\n\ntext\n1) x\n2) y\n\n+ [ ] t").unwrap();
    let ir = parse_document(&buf);
    let items: Vec<_> = ir
        .blocks
        .iter()
        .map(|block| match &block.kind {
            BlockKind::ListItem {
                ordered,
                number,
                spans,
                ..
            } => format!("{ordered} {number:?} {spans:?}"),
            BlockKind::TaskItem { checked, spans, .. } => format!("task {checked} {spans:?}"),
            BlockKind::Paragraph { spans } => format!("p {spans:?}"),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        items,
        [
            "false None [Text(\"one\")]",
            "false None [Text(\"two\")]",
            "p [Text(\"text\")]",
            "true Some(1) [Text(\"x\")]",
            "true Some(2) [Text(\"y\")]",
            "task false [Text(\"t\")]",
        ]
    );
}

#[test]
fn delimiters_in_plain_text_stay_text() {
    let text = |t: &str| InlineSpan::Text(t.to_string());
    for plain in [
        "2 * 3 * 4",
        "if a == b and c == d",
        "a ** b ** c",
        "x ~~ y ~~ z",
        "a *b * c",
        "``open ` run",
    ] {
        assert_eq!(parse_inlines(plain), [text(plain)], "{plain}");
    }
    assert_eq!(
        parse_inlines("snake\\_case \\| \\<"),
        [text("snake_case | <")]
    );
    assert_eq!(
        parse_inlines("``a ` b`` and `c`"),
        [
            InlineSpan::Code("a ` b".to_string()),
            text(" and "),
            InlineSpan::Code("c".to_string()),
        ]
    );
    // Real emphasis still renders, past a closer that cannot close.
    assert_eq!(
        parse_inlines("*a * b* **c ** d** ==e=="),
        [
            InlineSpan::Emphasis("a * b".to_string()),
            text(" "),
            InlineSpan::Strong("c ** d".to_string()),
            text(" "),
            InlineSpan::Highlight {
                color: None,
                text: "e".to_string()
            },
        ]
    );
    assert_eq!(
        parse_inlines("*a **b** c*"),
        [InlineSpan::Emphasis("a **b** c".to_string())]
    );
}

#[test]
fn parses_brackets_balanced_urls_embeds_images_highlights_and_lists() {
    let spans = parse_inlines(
        "[foo] and [Rust](https://en.wikipedia.org/wiki/Rust_(programming_language)) ![[img.png|200]] ![alt](https://example.com/a.png) ~~old~~ ==🟡 key== \\*escaped\\*",
    );
    assert!(spans.contains(&InlineSpan::Text("[foo] and ".to_string())));
    assert!(spans.contains(&InlineSpan::Link {
        label: "Rust".to_string(),
        url: "https://en.wikipedia.org/wiki/Rust_(programming_language)".to_string(),
        disposition: LinkDisposition::ExternalHttp,
    }));
    assert!(spans.contains(&InlineSpan::Embed {
        target: "img.png".to_string(),
        alias: Some("200".to_string()),
    }));
    assert!(spans.contains(&InlineSpan::Image {
        alt: "alt".to_string(),
        url: "https://example.com/a.png".to_string(),
        disposition: LinkDisposition::ExternalHttp,
    }));
    assert!(spans.contains(&InlineSpan::Strikethrough("old".to_string())));
    assert!(spans.contains(&InlineSpan::Highlight {
        color: Some("yellow".to_string()),
        text: "key".to_string(),
    }));
    assert!(spans.contains(&InlineSpan::Text(" *escaped*".to_string())));

    let buf = TextBuffer::from_str_checked("  3. third item\nline one\nline two").unwrap();
    let ir = parse_document(&buf);
    assert!(matches!(
        &ir.blocks[0].kind,
        BlockKind::ListItem {
            ordered: true,
            number: Some(3),
            indent: 1,
            ..
        }
    ));
    assert!(matches!(
        &ir.blocks[1].kind,
        BlockKind::Paragraph { spans } if spans == &[InlineSpan::Text("line one line two".to_string())]
    ));
}

#[test]
fn inline_parser_is_linear_on_pathological_256k_lines() {
    // Backtick runs of every length once: none has a closer of its length.
    let runs: String = (1..700).map(|n| "`".repeat(n) + "a").collect();
    for pathological in [
        "*[".repeat(120 * 1024),
        "* a ".repeat(64 * 1024),
        "*a ".repeat(85 * 1024),
        "**a ".repeat(64 * 1024),
        "==a ".repeat(64 * 1024),
        "`a``b".repeat(50 * 1024) + "```",
        runs,
    ] {
        let started = std::time::Instant::now();
        let spans = parse_inlines(&pathological);
        assert!(!spans.is_empty());
        assert!(
            started.elapsed().as_millis() < 250,
            "inline parser took {:?} on {:?}...",
            started.elapsed(),
            &pathological[..8]
        );
    }
}

#[test]
fn unclosed_fence_openers_parse_in_linear_time() {
    // Each line opens a fence that never closes ("```a" can't be a closer).
    let doc = "```a\n".repeat(40_000);
    let buf = TextBuffer::from_str_checked(&doc).unwrap();
    let started = std::time::Instant::now();
    let ir = parse_document(&buf);
    let elapsed = started.elapsed();
    assert!(
        !ir.blocks
            .iter()
            .any(|b| matches!(b.kind, BlockKind::CodeFence { .. })),
        "unclosed openers must not become code fences"
    );
    // Linear is ~55 ms here on an M-series debug build and ~280 ms on a
    // Windows CI runner; the quadratic bug this guards took seconds. 250 ms
    // failed on CI while parsing stayed linear.
    assert!(elapsed.as_millis() < 1000, "took {elapsed:?}");
}

#[test]
fn fence_close_index_respects_char_and_min_length() {
    let buf = TextBuffer::from_str_checked("````\ncode\n```\nmore\n````\nafter").unwrap();
    let ir = parse_document(&buf);
    match &ir.blocks[0].kind {
        BlockKind::CodeFence { code, .. } => assert_eq!(code, "code\n```\nmore"),
        other => panic!("expected fence, got {other:?}"),
    }
    let tilde_only = TextBuffer::from_str_checked("~~~\nx\n```").unwrap();
    assert!(!parse_document(&tilde_only)
        .blocks
        .iter()
        .any(|b| matches!(b.kind, BlockKind::CodeFence { .. })));
}

/// Wikilinks/embeds and tags the shared `jasper_core::scanner` (used by the
/// Tauri indexer) finds must match what the GPU inline parser renders.
/// Known, deliberately excluded divergences: code spans of two or more
/// backticks (the GPU pairs single ones), `\[[escaped]]` (GPU honors the
/// escape), and links/tags nested inside `**`/`*`/`~~`/`==` (GPU flattens
/// emphasis to plain text).
#[test]
fn inline_parser_matches_core_scanner_on_links_and_tags() {
    use jasper_core::scanner::{scan, split_alias, Span};

    let corpus = [
        "See [[Target|Alias]] and ![[img.png]] #real #nested/tag",
        "a:#colon b#mid →#arrow é#accent #123 #1a #-dash #under_score",
        "`[[in code]] #code` then [[After]] #after",
        "5` then [[After]] #after",
        "[[Folder/Note#Heading|Shown]] ![[Embed#^block]] #x/y/z",
        "[md](https://example.com) [[One]][[Two]] #a#b",
        "#start text #ünïcode #日本語 end#no",
        "[Setup](#setup) and [[Note\\|alias]] #real",
        "\u{3000}#タグ 。#文 日本#x #हिन्दी",
    ];
    for line in corpus {
        let (mut core_links, mut core_tags) = (Vec::new(), Vec::new());
        scan(line, |span| match span {
            Span::Link(l) => {
                let target = split_alias(l.inner).0.trim();
                core_links.push((l.is_embed, target.to_string()));
            }
            Span::Tag { name, .. } => core_tags.push(format!("#{name}")),
            Span::Text(_) => {}
        });

        let (mut gpu_links, mut gpu_tags) = (Vec::new(), Vec::new());
        for span in parse_inlines(line) {
            match span {
                InlineSpan::Wikilink { target, .. } => gpu_links.push((false, target)),
                InlineSpan::Embed { target, .. } => gpu_links.push((true, target)),
                InlineSpan::Tag(tag) => gpu_tags.push(tag),
                _ => {}
            }
        }
        assert_eq!(gpu_links, core_links, "links differ for {line:?}");
        assert_eq!(gpu_tags, core_tags, "tags differ for {line:?}");
    }
}

/// The URL kept on a span must be the one that was classified: sanitizing
/// after classifying turned `java\u{85}script:` (classified relative) into a
/// stored `javascript:`.
#[test]
fn link_disposition_matches_the_stored_url() {
    for src in [
        "[x](java\u{85}script:alert(1))",
        "![x](java\u{85}script:alert(1))",
    ] {
        let spans = parse_inlines(src);
        let (url, disposition) = match &spans[0] {
            InlineSpan::Link {
                url, disposition, ..
            }
            | InlineSpan::Image {
                url, disposition, ..
            } => (url.clone(), disposition.clone()),
            other => panic!("{other:?}"),
        };
        assert!(url.starts_with("javascript:"), "{url:?}");
        assert!(
            matches!(disposition, LinkDisposition::Blocked { .. }),
            "{src:?} -> {disposition:?}"
        );
    }
    // A raw form that is blocked stays blocked even if sanitizing cleans it.
    let spans = parse_inlines("[x](https://example.com/\u{202E}exe)");
    assert!(matches!(
        &spans[0],
        InlineSpan::Link {
            disposition: LinkDisposition::Blocked { .. },
            ..
        }
    ));
}
