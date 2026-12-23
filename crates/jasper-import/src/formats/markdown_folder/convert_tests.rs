//! Tests for the inline-tag conversion (port of the markdown
//! convert.test.ts): every recorded fixture round-trips untouched with the
//! pass off and matches its recording with tags-as-properties on, plus the
//! CRLF and code-span cases the fixtures do not carry.

use super::convert::*;
use std::path::PathBuf;

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/markdown")
}

#[test]
fn recorded_fixtures_move_tags_into_properties() {
    let dir = fixture_dir();
    let mut fixtures: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("fixture directory")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("md"))
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "expected at least one .md fixture");

    for path in fixtures {
        let name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("stem")
            .to_string();
        let content = std::fs::read_to_string(&path).expect("fixture readable");

        // A conversion with nothing turned on must not touch the note.
        let untouched = convert_markdown_note(&content, false);
        assert_eq!(untouched.markdown, content, "{name}: identity pass");
        assert_eq!(untouched.tags, Vec::<String>::new());

        let converted = convert_markdown_note(&content, true);
        let expected_path = dir
            .join("expected")
            .join(&name)
            .join("tags-as-properties.md");
        let expected = std::fs::read_to_string(&expected_path)
            .unwrap_or_else(|e| panic!("missing recording {expected_path:?}: {e}"));
        assert_eq!(
            converted.markdown, expected,
            "fixture {name} does not match its recording"
        );
    }
}

#[test]
fn crlf_endings_and_fenced_code_survive() {
    let content = [
        "#outside",
        "",
        "Hello #inline world",
        "",
        "```c",
        "#include <stdio.h>",
        "",
        "#define SIZE 8",
        "```",
        "",
        "~~~",
        "#pragma once",
        "",
        "#undef SIZE",
        "~~~",
        "",
    ]
    .join("\r\n");
    let converted = convert_markdown_note(&content, true);

    assert_eq!(
        converted.tags,
        vec!["outside".to_string(), "inline".to_string()]
    );
    assert_eq!(
        converted.markdown,
        [
            "---",
            "tags:",
            "  - outside",
            "  - inline",
            "---",
            "Hello world",
            "",
            "```c",
            "#include <stdio.h>",
            "",
            "#define SIZE 8",
            "```",
            "",
            "~~~",
            "#pragma once",
            "",
            "#undef SIZE",
            "~~~",
            "",
        ]
        .join("\r\n")
    );
}

#[test]
fn a_backtick_run_with_a_backtick_after_it_is_a_code_span_not_a_fence() {
    let converted = convert_markdown_note("```a``` #after\n#later\n", true);

    assert_eq!(
        converted.tags,
        vec!["after".to_string(), "later".to_string()]
    );
    assert_eq!(
        converted.markdown,
        "---\ntags:\n  - after\n  - later\n---\n```a```\n"
    );
}

#[test]
fn tags_merge_into_existing_frontmatter_in_order() {
    let converted = convert_markdown_note(
        "---\ntitle: A\ntags:\n  - books\ncreated: 2024\n---\nBody #books #fiction.",
        true,
    );
    assert_eq!(
        converted.tags,
        vec!["books".to_string(), "fiction".to_string()]
    );
    // The key keeps its place in the block; stripping the inline tags
    // leaves the separator the reference's own matcher leaves behind.
    assert_eq!(
        converted.markdown,
        "---\ntitle: A\ntags:\n  - books\n  - fiction\ncreated: 2024\n---\nBody ."
    );
}

#[test]
fn tags_are_added_to_frontmatter_that_has_none() {
    let converted = convert_markdown_note("---\ntitle: X\n---\nbody #foo\n", true);
    let (map, body) =
        crate::util::parse_front_matter_block(&converted.markdown).expect("valid frontmatter");
    assert_eq!(map["title"], "X");
    assert_eq!(map["tags"], serde_json::json!(["foo"]));
    assert_eq!(body, "body\n");
}

#[test]
fn a_note_whose_frontmatter_cannot_be_read_is_left_alone() {
    // A folded plain scalar is valid YAML outside the crate's subset.
    let content = "---\ndesc: long\n  continued\n---\nbody #foo\n";
    let converted = convert_markdown_note(content, true);
    assert_eq!(converted.markdown, content);
    assert_eq!(converted.tags, Vec::<String>::new());
}

#[test]
fn all_numeric_tags_are_left_in_place() {
    let converted = convert_markdown_note("Issue #12 stays, and #1 too.\n", true);
    assert_eq!(converted.tags, Vec::<String>::new());
    assert_eq!(converted.markdown, "Issue #12 stays, and #1 too.\n");
}

#[test]
fn tags_inside_brackets_or_links_are_not_tags() {
    let converted = convert_markdown_note(
        "leave (#unclaimed) and `](#heading)` and [text](https://example.com/x#anchor) alone\n",
        true,
    );
    assert_eq!(converted.tags, Vec::<String>::new());
}

#[test]
fn path_like_tags_survive_but_edges_do_not_start_or_end_them() {
    let converted =
        convert_markdown_note("#planning/2026 and #a-b ok, #/bad and #bad/ not\n", true);
    assert_eq!(
        converted.tags,
        vec!["planning/2026".to_string(), "a-b".to_string()]
    );
}

#[test]
fn a_tag_only_line_between_blanks_takes_one_blank_with_it() {
    let converted = convert_markdown_note("above\n\n#lone\n\nbelow\n", true);
    assert_eq!(
        converted.markdown,
        "---\ntags:\n  - lone\n---\nabove\n\nbelow\n"
    );
}

#[test]
fn has_absolute_link_spots_vault_breaking_targets() {
    assert!(has_absolute_link("see [[/Notes/Target]]"));
    assert!(has_absolute_link("![[ /Notes/Target ]]"));
    assert!(has_absolute_link("go to [a](/root/file.md)"));
    assert!(has_absolute_link("go to [a](</root/file.md>)"));
    assert!(!has_absolute_link("relative [a](folder/file.md) stays"));
    assert!(!has_absolute_link("[[Notes/Target]] relative"));
}

#[test]
fn tags_added_to_crlf_frontmatter_keep_its_line_breaks() {
    let converted = convert_markdown_note("---\r\ntitle: X\r\nn: 1\r\n---\r\nbody #foo\r\n", true);
    assert_eq!(
        converted.markdown,
        "---\r\ntitle: X\r\nn: 1\r\ntags:\r\n  - foo\r\n---\r\nbody\r\n"
    );
}
