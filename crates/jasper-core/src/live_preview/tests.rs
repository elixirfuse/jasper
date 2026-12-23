use super::*;

fn utf16_slice(src: &str, from: usize, to: usize) -> String {
    let u16s: Vec<u16> = src.encode_utf16().collect();
    String::from_utf16_lossy(&u16s[from..to])
}

#[test]
fn parses_frontmatter_headings_and_hr() {
    let doc_str = "---\ntitle: Test\ntags: [a]\n---\n\n# Heading 1\n## Sub\n---\n";
    let doc = parse_document(doc_str);
    assert!(doc.frontmatter.is_some());
    let fm = doc.frontmatter.unwrap();
    assert_eq!(
        utf16_slice(doc_str, fm.from, fm.to),
        "---\ntitle: Test\ntags: [a]\n---"
    );

    assert!(doc.blocks.iter().any(|b| matches!(
        b,
        LpBlock::Heading { level: 1, marker_from, marker_to, .. }
        if utf16_slice(doc_str, *marker_from, *marker_to) == "# "
    )));
    assert!(doc.blocks.iter().any(|b| matches!(
        b,
        LpBlock::HorizontalRule { from, to }
        if utf16_slice(doc_str, *from, *to) == "---"
    )));
}

#[test]
fn utf16_offsets_align_across_emoji_and_cjk() {
    let doc_str = "==🔴 重要なテキスト== and **bold**\n";
    let doc = parse_document(doc_str);

    let hl = doc.inlines.iter().find_map(|i| match i {
        LpInline::Highlight {
            from,
            to,
            color,
            color_end,
            ..
        } => Some((*from, *to, color.clone(), *color_end)),
        _ => None,
    });
    let (from, to, color, color_end) = hl.expect("highlight");
    assert_eq!(utf16_slice(doc_str, from, to), "==🔴 重要なテキスト==");
    assert_eq!(color.as_deref(), Some("red"));
    assert_eq!(utf16_slice(doc_str, color_end, to - 2), "重要なテキスト");

    let strong = doc.inlines.iter().find_map(|i| match i {
        LpInline::Strong { from, to, .. } => Some((*from, *to)),
        _ => None,
    });
    let (sf, st) = strong.expect("strong");
    assert_eq!(utf16_slice(doc_str, sf, st), "**bold**");
}

#[test]
fn parses_callout_and_table_cells_with_exact_utf16_offsets() {
    let doc_str = "> [!tip]+ Custom Title\n> Body line\n\n| Name | Score |\n| :--- | ---: |\n| Alice | **100** |\n";
    let doc = parse_document(doc_str);

    let callout = doc.blocks.iter().find_map(|b| match b {
        LpBlock::Callout {
            callout_type,
            fold,
            title,
            ..
        } => Some((callout_type.as_str(), *fold, title.as_str())),
        _ => None,
    });
    assert_eq!(callout, Some(("tip", Some('+'), "Custom Title")));

    let table = doc.blocks.iter().find_map(|b| match b {
        LpBlock::Table {
            alignments,
            headers,
            rows,
            ..
        } => Some((alignments, headers, rows)),
        _ => None,
    });
    let (aligns, headers, rows) = table.expect("table");
    assert_eq!(aligns, &[TableAlign::Left, TableAlign::Right]);
    assert_eq!(headers[0].text, "Name");
    assert_eq!(utf16_slice(doc_str, headers[0].from, headers[0].to), "Name");
    assert_eq!(rows[0][1].text, "**100**");
    assert_eq!(
        utf16_slice(doc_str, rows[0][1].from, rows[0][1].to),
        "**100**"
    );
}

#[test]
fn parses_tasks_wikilinks_mermaid_and_math() {
    let doc_str = "- [x] Done [[Note A|Alias]] and ![[img.png#invert|250x120]]\n```mermaid\ngraph TD;\n```\n$$\nx^2\n$$\nInline $a+b$ and #work/2026 %%secret%%\n";
    let doc = parse_document(doc_str);

    assert!(doc.blocks.iter().any(|b| matches!(
        b,
        LpBlock::ListItem {
            marker: ListMarkerKind::Task { check_char: 'x', check_from, check_to },
            ..
        } if utf16_slice(doc_str, *check_from, *check_to) == "[x]"
    )));
    assert!(doc.blocks.iter().any(|b| matches!(
        b,
        LpBlock::CodeBlock { is_mermaid: true, lang, .. } if lang == "mermaid"
    )));
    assert!(doc.blocks.iter().any(|b| matches!(
        b,
        LpBlock::MathBlock { tex_from, tex_to, .. } if utf16_slice(doc_str, *tex_from, *tex_to) == "x^2"
    )));

    assert!(doc.inlines.iter().any(|i| matches!(
        i,
        LpInline::Wikilink { target, display, is_embed: false, .. }
        if target == "Note A" && display == "Alias"
    )));
    assert!(doc.inlines.iter().any(|i| matches!(
        i,
        LpInline::Wikilink { target, is_embed: true, width: Some(250), height: Some(120), invert: true, .. }
        if target == "img.png"
    )));
    assert!(doc
        .inlines
        .iter()
        .any(|i| matches!(i, LpInline::InlineMath { .. })));
    assert!(doc
        .inlines
        .iter()
        .any(|i| matches!(i, LpInline::Tag { name, .. } if name == "work/2026")));
    assert!(doc
        .inlines
        .iter()
        .any(|i| matches!(i, LpInline::Comment { .. })));
}

#[test]
fn rejects_dangerous_schemes_and_handles_pathological_delimiters() {
    let evil = "[click](javascript:alert(1)) ".to_string() + &"*".repeat(4096);
    let doc = parse_document(&evil);
    assert!(!doc
        .inlines
        .iter()
        .any(|i| matches!(i, LpInline::MdLink { .. })));
}

#[test]
fn adjacent_delimiters_do_not_cross_match() {
    let s = "**first**, **second** and ==a==, ==b== and **bold *nested* text**";
    let doc = parse_document(s);
    let strongs: Vec<String> = doc
        .inlines
        .iter()
        .filter_map(|i| match i {
            LpInline::Strong { from, to, .. } => Some(utf16_slice(s, *from, *to)),
            _ => None,
        })
        .collect();
    assert_eq!(
        strongs,
        vec!["**first**", "**second**", "**bold *nested* text**"]
    );

    let hls: Vec<String> = doc
        .inlines
        .iter()
        .filter_map(|i| match i {
            LpInline::Highlight { from, to, .. } => Some(utf16_slice(s, *from, *to)),
            _ => None,
        })
        .collect();
    assert_eq!(hls, vec!["==a==", "==b=="]);

    assert!(doc.inlines.iter().any(|i| matches!(
        i,
        LpInline::Emphasis { from, to, .. } if utf16_slice(s, *from, *to) == "*nested*"
    )));
}

#[test]
fn an_escaped_pipe_in_a_table_link_is_the_separator() {
    let src = "| a |\n| - |\n| [[Note\\|Al]] ![[p.png\\|100]] |\n";
    let links: Vec<_> = parse_document(src)
        .inlines
        .into_iter()
        .filter_map(|i| match i {
            LpInline::Wikilink {
                target,
                display_from,
                display_to,
                width,
                ..
            } => Some((target, utf16_slice(src, display_from, display_to), width)),
            _ => None,
        })
        .collect();
    assert_eq!(
        links,
        [
            ("Note".to_string(), "Al".to_string(), None),
            ("p.png".to_string(), "p.png".to_string(), Some(100)),
        ]
    );
}

/// Openers without a closer, or with one far closer, used to search the rest of
/// the paragraph again each: 20,000 of them took a minute in a release build.
/// Linear work is well under a second here, so the limit leaves room for a
/// loaded machine and still tells the two apart.
#[test]
fn openers_without_a_near_closer_parse_in_linear_time() {
    let shapes: [(&str, &str); 15] = [
        ("*note text\n", ""),
        ("_note text\n", ""),
        ("==note text\n", ""),
        ("~~note text\n", ""),
        ("*a ", "b*"),
        ("[a ", ""),
        ("[a ", "]"),
        ("[a ", "\n]("),
        ("[a ", "](javascript:x)"),
        ("[^a ", "]"),
        ("[[a ", "]]"),
        ("=", ""),
        ("[a](", ""),
        ("[[`]] *x ", ""),
        ("```a\n", ""),
    ];
    for (unit, tail) in shapes {
        let doc = unit.repeat(20_000) + tail;
        let started = std::time::Instant::now();
        std::hint::black_box(parse_document(&doc));
        let took = started.elapsed();
        assert!(took.as_secs() < 5, "{unit:?} + {tail:?} took {took:?}");
    }
}

#[test]
fn openers_sharing_one_closer_all_keep_their_emphasis() {
    let doc_str = "*a `*` \\* *b\nc* and [x [y](z) [^n] [[W]]\n";
    let doc = parse_document(doc_str);
    let slices: Vec<String> = doc
        .inlines
        .iter()
        .filter_map(|i| match i {
            LpInline::Emphasis { from, to, .. }
            | LpInline::MdLink { from, to, .. }
            | LpInline::FootnoteRef { from, to, .. }
            | LpInline::Wikilink { from, to, .. } => Some(utf16_slice(doc_str, *from, *to)),
            _ => None,
        })
        .collect();
    assert_eq!(
        slices,
        ["*a `*` \\* *b\nc*", "*b\nc*", "[x [y](z)", "[^n]", "[[W]]"]
    );
}
