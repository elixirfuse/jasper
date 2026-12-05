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
    let pathological = "*[".repeat(120 * 1024);
    let started = std::time::Instant::now();
    let spans = parse_inlines(&pathological);
    assert!(!spans.is_empty());
    assert!(
        started.elapsed().as_millis() < 250,
        "inline parser took {:?}",
        started.elapsed()
    );
}
