//! Tests for the Tomboy conversion core: the recorded `.note` fixtures
//! and their expected markdown (port of tomboy convert.test.ts), plus
//! bounded-input resilience and the conversion rules the fixtures do not
//! cover.

use super::core::*;
use crate::time;
use crate::util;
use std::path::PathBuf;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tomboy")
}

/// Every recorded `.note` fixture converts to the markdown recorded under
/// `expected/<stem>/<sanitized title>.md` — the file name the importer
/// would give it, holding the body it would write.
#[test]
fn recorded_fixtures_convert_to_their_expected_markdown() {
    let dir = fixture_dir();
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fixture directory")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("note"))
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "expected at least one .note fixture");

    for path in fixtures {
        let stem = path.file_stem().and_then(|s| s.to_str()).expect("stem");
        let bytes = std::fs::read(&path).expect("fixture readable");
        let xml = crate::encoding::decode_text(&bytes);

        let note = parse_tomboy_note(&xml).unwrap_or_else(|e| panic!("{stem}: {e}"));
        let mut converter = TomboyCoreConverter::new(TomboySettings::default());
        let markdown = converter.convert_to_markdown(&note);

        let name = format!("{}.md", util::sanitize_file_name(&note.title, ""));
        let expected_path = dir.join("expected").join(stem).join(&name);
        let expected = std::fs::read_to_string(&expected_path)
            .unwrap_or_else(|e| panic!("missing recording {expected_path:?}: {e}"));
        assert_eq!(
            markdown, expected,
            "fixture {stem} does not match its recording"
        );
    }
}

#[test]
fn parses_title_dates_and_notebook_tags() {
    let xml = r#"<note version="0.3" xmlns:link="http://example.com/link" xmlns:size="http://example.com/size">
  <title>My Note</title>
  <text xml:space="preserve"><note-content version="0.1">My Note

Body text.</note-content></text>
  <create-date>2025-09-10T22:13:14.9340200+02:00</create-date>
  <last-change-date>2025-09-10T23:15:20,616889Z</last-change-date>
  <tags>
    <tag>system:notebook:work</tag>
  </tags>
</note>"#;
    let note = parse_tomboy_note(xml).expect("parse");
    assert_eq!(note.title, "My Note");
    // 2025-09-10T22:13:14.934+02:00 is 20:13:14.934 UTC (milliseconds kept;
    // only the frontmatter rendering cuts to whole seconds).
    assert_eq!(
        note.created_ms,
        time::unix_ms_from_iso8601("2025-09-10T20:13:14.934Z")
    );
    // Comma decimal separator parses the same way.
    assert_eq!(
        note.changed_ms,
        time::unix_ms_from_iso8601("2025-09-10T23:15:20.616889Z")
    );
    assert_eq!(note.tags, vec!["system:notebook:work".to_string()]);

    // Tomboy writes one element per tag, in any order, a line each.
    let one = "<tag>system:notebook:work</tag>";
    for tags in [
        "<tag>system:template</tag>\n    <tag>system:notebook:Work</tag>",
        "<tag>system:notebook:Work</tag>\n    <tag>system:template</tag>",
        "system:notebook:Work, system:template",
    ] {
        let note = parse_tomboy_note(&xml.replace(one, tags)).expect("parse");
        assert_eq!(note.tags.len(), 2, "{tags}: {:?}", note.tags);
        let markdown =
            TomboyCoreConverter::new(TomboySettings::default()).convert_to_markdown(&note);
        assert!(
            markdown.contains("\ntags: [\"Work\", \"template\"]\n"),
            "{tags}: {markdown}"
        );
    }
}

/// The body one line of note content converts to.
fn convert_line(content: &str) -> String {
    let note = parse_tomboy_note(&format!(
        "<note><title>N</title><text><note-content>{content}</note-content></text></note>"
    ))
    .expect("parse");
    TomboyCoreConverter::new(TomboySettings::default()).convert_to_markdown(&note)
}

#[test]
fn monospace_text_is_written_as_it_is() {
    for (content, expected) in [
        ("my_var[0] \\n", "x `my_var[0] \\n`"),
        ("a `b` c", "x ``a `b` c``"),
        ("`b`", "x `` `b` ``"),
        ("a <bold>b</bold>c", "x `a` **`b`**`c`"),
        ("a</monospace><monospace> b", "x `a b`"),
        ("<link:url>e.com/a_b</link:url>", "x `e.com/a_b`"),
    ] {
        assert_eq!(
            convert_line(&format!("x <monospace>{content}</monospace>")),
            expected
        );
    }
    // In a code span it would be no link.
    assert_eq!(
        convert_line("x <monospace>a<link:internal>T</link:internal></monospace>"),
        "x `a`[[T]]"
    );
}

#[test]
fn urls_are_written_without_escapes() {
    for (url, expected) in [
        ("https://e.com/a_b#c_d", "<https://e.com/a_b#c_d>"),
        ("https://e.com/a#b?c=d", "https://e.com/a#b?c=d"),
        ("www.e.com/a_b", "www.e.com/a_b"),
        ("/home/me/my_file 1.txt", "/home/me/my_file 1.txt"),
        ("C:\\my_file", "C:\\my_file"),
    ] {
        assert_eq!(
            convert_line(&format!("see <link:url>{url}</link:url> now")),
            format!("see {expected} now")
        );
    }
}

#[test]
fn formatting_ends_where_the_note_ends_it() {
    assert_eq!(
        convert_line("<strikethrough><bold>a</bold></strikethrough><bold> b</bold> c"),
        "~~**a**~~ **b** c"
    );
    assert_eq!(
        convert_line("<strikethrough><bold>a</bold></strikethrough><bold> </bold>c"),
        "~~**a**~~ c"
    );
    // A marker after a space would not close.
    assert_eq!(convert_line("<bold>a<italic> </italic></bold>c"), "**a** c");
}

#[test]
fn a_note_without_a_title_is_untitled() {
    let note = parse_tomboy_note("<note><text><note-content>hello</note-content></text></note>")
        .expect("parse");
    assert_eq!(note.title, "Untitled");
    assert_eq!(note.content.len(), 1);
    assert_eq!(note.content[0].sections[0].text, "hello");
}

#[test]
fn entities_decode_in_text() {
    let note = parse_tomboy_note(
        "<note><title>T</title><text><note-content>a &lt;b&gt; &amp; c</note-content></text></note>",
    )
    .expect("parse");
    assert_eq!(note.content[0].sections[0].text, "a <b> & c");
}

#[test]
fn plain_and_bold_lines_render() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>plain <bold>bold text</bold> after</note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    assert_eq!(
        converter.convert_to_markdown(&note),
        "plain **bold text** after"
    );
}

#[test]
fn internal_links_become_wikilinks_with_sanitized_text() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>see <link:internal>Target #note</link:internal> here</note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    // The link text goes through the file-name sanitization so it still
    // reaches the imported note (the `#` the vault refuses is dropped).
    assert_eq!(
        converter.convert_to_markdown(&note),
        "see [[Target note]] here"
    );
}

#[test]
fn nested_lists_indent_four_spaces_a_level() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>N\n<list><list-item>top\n<list><list-item>inner</list-item></list></list-item></list></note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    // Title dropped (it survives sanitization), body starts with the list.
    assert!(markdown.contains("- top\n    - inner"), "{markdown}");
}

#[test]
fn todo_headings_turn_lists_into_checkboxes() {
    let xml = "<note><title>Plan</title><text><note-content>Plan\n\n<size:huge>TODO</size:huge>\n\n<list><list-item><strikethrough>done thing</strikethrough>\n</list-item><list-item>open thing</list-item></list></note-content></text></note>";
    let note = parse_tomboy_note(xml).expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(markdown.contains("## TODO"), "{markdown}");
    assert!(markdown.contains("- [x] done thing"), "{markdown}");
    assert!(markdown.contains("- [ ] open thing"), "{markdown}");
}

#[test]
fn todo_mode_ends_when_a_non_todo_heading_passes() {
    let xml = "<note><title>Plan</title><text><note-content>Plan\n\n<size:huge>TODO</size:huge>\n\n<list><list-item>still on</list-item></list>\n\n<size:huge>Done</size:huge>\n\n<list><list-item>off now</list-item></list></note-content></text></note>";
    let note = parse_tomboy_note(xml).expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(markdown.contains("- [ ] still on"), "{markdown}");
    assert!(markdown.contains("- off now"), "{markdown}");
}

#[test]
fn headings_follow_the_size_and_bold_ladder() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>N\n\n<size:huge>huge</size:huge>\n\n<size:large>large</size:large>\n\n<size:huge><bold>huge bold</bold></size:huge>\n\n<bold>bold only</bold></note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(markdown.contains("## huge\n"), "{markdown}");
    assert!(markdown.contains("#### large\n"), "{markdown}");
    assert!(markdown.contains("# huge bold\n"), "{markdown}");
    assert!(markdown.contains("##### bold only"), "{markdown}");
}

#[test]
fn special_characters_are_escaped_in_plain_text() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>a *star* _under_ `tick` [brack] #hash</note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(
        markdown.contains("a \\*star\\* \\_under\\_ \\`tick\\` \\[brack\\] \\#hash"),
        "{markdown}"
    );
}

#[test]
fn formatting_spans_open_in_the_canonical_order() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>N\n\n<bold><italic><strikethrough><highlight><monospace>deep</monospace></highlight></strikethrough></italic></bold></note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    // The all-bold line renders as a heading, which consumes the bold
    // span; the remaining spans open in canonical order and close in
    // reverse.
    assert!(markdown.contains("##### ~~==*`deep`*==~~"), "{markdown}");
}

#[test]
fn formatting_spans_away_from_a_heading_open_in_canonical_order() {
    let note = parse_tomboy_note(
        "<note><title>N</title><text><note-content>N\n\nPlain <bold><italic><strikethrough><highlight><monospace>deep</monospace></highlight></strikethrough></italic></bold> text.</note-content></text></note>",
    )
    .expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(markdown.contains("~~==***`deep`***==~~"), "{markdown}");
}

#[test]
fn keep_title_modes_control_the_h1() {
    let xml = "<note><title>Weird: Title?</title><text><note-content>Weird: Title?\n\nBody.</note-content></text></note>";
    let note = parse_tomboy_note(xml).expect("parse");
    let base = TomboySettings::default();

    // Automatic: sanitization loses the punctuation, so the title stays.
    let mut converter = TomboyCoreConverter::new(base.clone());
    assert!(converter
        .convert_to_markdown(&note)
        .contains("# Weird: Title?"));

    let mut converter = TomboyCoreConverter::new(TomboySettings {
        keep_title: KeepTitleMode::Yes,
        ..base.clone()
    });
    assert!(converter
        .convert_to_markdown(&note)
        .contains("# Weird: Title?"));

    let mut converter = TomboyCoreConverter::new(TomboySettings {
        keep_title: KeepTitleMode::No,
        ..base
    });
    let markdown = converter.convert_to_markdown(&note);
    assert!(!markdown.contains("# Weird: Title?"), "{markdown}");
    assert!(markdown.contains("Body."));
}

#[test]
fn a_plain_title_is_dropped_from_the_body_automatically() {
    let xml =
        "<note><title>Plain</title><text><note-content>Plain\n\nBody.</note-content></text></note>";
    let note = parse_tomboy_note(xml).expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(!markdown.contains("Plain\n"), "{markdown}");
    assert!(markdown.contains("Body."));
}

#[test]
fn frontmatter_holds_created_changed_and_notebook_tags() {
    // Tags are the text content of the <tags> element (comma separated in
    // real exports); the frontmatter carries seconds-precision UTC dates.
    let xml = "<note><title>T</title><text><note-content>T\n\nBody.</note-content></text><create-date>2025-09-04T22:54:02.5630180+02:00</create-date><last-change-date>2025-09-04T22:56:53.9751960+02:00</last-change-date><tags><tag>system:notebook:odoo, system:template</tag></tags></note>";
    let note = parse_tomboy_note(xml).expect("parse");
    let mut converter = TomboyCoreConverter::new(TomboySettings::default());
    let markdown = converter.convert_to_markdown(&note);
    assert!(
        markdown.starts_with(
            "---\ncreated: 2025-09-04T20:54:02\nchanged: 2025-09-04T20:56:53\ntags: [\"odoo\", \"template\"]\n---\n\n"
        ),
        "{markdown}"
    );
}

#[test]
fn truncated_xml_is_an_error_not_a_panic() {
    // Unterminated markup must surface as a bounded error, never a panic
    // or a hang; content that merely ends early parses through.
    for broken in [
        "<note><title>x</title><oops attr=\"never closed</note>",
        "<note><title>a < b</title></note>",
        "<![CDATA[never ends",
        "<!-- never ends",
    ] {
        assert!(
            parse_tomboy_note(broken).is_err(),
            "expected a bounded error for {broken:?}"
        );
    }
    // Sloppier shapes still parse without panicking.
    for tolerated in [
        "<note><title>x",
        "<note><text><note-content>never closed",
        "<note></notnote>",
    ] {
        let _ = parse_tomboy_note(tolerated);
    }
}

#[test]
fn deeply_nested_content_hits_the_depth_cap_as_an_error() {
    let deep = format!(
        "<note><title>T</title><text><note-content>{}x{}</note-content></text></note>",
        "<bold>".repeat(200),
        "</bold>".repeat(200)
    );
    assert!(parse_tomboy_note(&deep).is_err(), "deep nesting must error");
}

#[test]
fn huge_documents_hit_the_event_budget_as_an_error() {
    // A document made of many tiny elements would otherwise decompose into
    // an unbounded number of events (two per element here).
    let mut xml = String::from("<note><title>T</title><text><note-content>");
    for _ in 0..600_000 {
        xml.push_str("<bold></bold>");
    }
    xml.push_str("</note-content></text></note>");
    let result = parse_tomboy_note(&xml);
    assert!(result.is_err(), "event budget must stop the walk");
}

#[test]
fn deep_paths_are_shared_not_copied_per_line() {
    // Every text piece used to carry its own copy of the element path, so
    // a deep path times many short lines multiplied the input: 30 nested
    // lists with 100,000 one-character lines (200 KB of text) allocated
    // about 45 MB of path strings. Pieces of one element now share one.
    let xml = format!(
        "<note><title>T</title><text><note-content>{}{}{}</note-content></text></note>",
        "<list><list-item>".repeat(30),
        "a\n".repeat(100_000),
        "</list-item></list>".repeat(30)
    );
    let note = parse_tomboy_note(&xml).expect("parses");
    let mut seen = std::collections::HashSet::new();
    let mut unique_bytes = 0usize;
    let mut sections = 0usize;
    for line in &note.content {
        for section in &line.sections {
            sections += 1;
            if seen.insert(section.xml_path.as_ptr()) {
                unique_bytes += section.xml_path.len();
            }
        }
    }
    assert_eq!(sections, 100_000);
    assert!(unique_bytes < 64 * 1024, "{unique_bytes} bytes of paths");
}

#[test]
fn notebook_tags_cannot_break_out_of_the_frontmatter_list() {
    // A tag is quoted into `tags: ["..."]`; a `"` or line break in it used
    // to close the string and inject frontmatter keys of its own.
    let xml = "<note><title>T</title><text><note-content>T\nbody</note-content></text>\
               <tags><tag>system:notebook:a\"]\ninjected: yes\nb: [\"c\\</tag></tags></note>";
    let note = parse_tomboy_note(xml).expect("parses");
    let markdown = TomboyCoreConverter::new(TomboySettings::default()).convert_to_markdown(&note);
    let frontmatter = markdown.split("\n---").next().unwrap();
    assert!(
        !frontmatter
            .lines()
            .any(|line| line.starts_with("injected:")),
        "{markdown}"
    );
    let parsed = crate::yaml::parse_yaml(frontmatter.trim_start_matches("---\n"))
        .and_then(|yaml| yaml.to_json_map())
        .expect("frontmatter parses");
    assert_eq!(
        parsed["tags"],
        serde_json::json!(["a\"]\ninjected: yes\nb: [\"c\\"])
    );
}

#[test]
fn huge_xml_tag_name_wrapping_many_siblings_caps_path_bytes() {
    let tag = "t".repeat(100_000);
    let inner = "<x>a</x>".repeat(500);
    let xml = format!(
        "<note><title>T</title><text><note-content><{tag}>{inner}</{tag}></note-content></text></note>"
    );
    let note = parse_tomboy_note(&xml).expect("parses");
    let total_path_bytes: usize = note
        .content
        .iter()
        .flat_map(|line| &line.sections)
        .map(|section| section.xml_path.len())
        .sum();
    assert!(
        total_path_bytes < 512 * 1024,
        "paths blew up to {total_path_bytes} bytes"
    );
}
