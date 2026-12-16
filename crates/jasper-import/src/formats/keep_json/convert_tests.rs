//! Tests for the Google Keep note conversion (port of keep convert.test.ts).
//! (Split from the implementation file to keep both sides readable.)

use super::*;
use crate::formats::keep_json::models::{has_valid_keep_timestamps, parse_keep_json};
use serde_json::json;

fn note_json(body: Value) -> KeepJson {
    parse_keep_json(&body)
}

fn note_with_timestamps(mut extra: Value) -> KeepJson {
    if let Some(obj) = extra.as_object_mut() {
        obj.insert("createdTimestampUsec".into(), json!(1));
        obj.insert("userEditedTimestampUsec".into(), json!(1));
    }
    parse_keep_json(&extra)
}

#[test]
fn turns_keep_state_into_tags() {
    let note = note_json(json!({
        "color": "RED",
        "isPinned": true,
        "isArchived": true,
        "isTrashed": true,
        "tasks": [{ "id": "task-1" }],
        "labels": [{ "name": "Recipes" }],
        "title": "Something",
        "textContent": "body",
    }));
    let converted = convert_keep_note(&note, "Something", false, &identity);
    for tag in [
        "Keep/Color/Red",
        "Keep/Pinned",
        "Keep/Task",
        "Keep/Archived",
        "Keep/Deleted",
        "Keep/Label/Recipes",
    ] {
        assert!(
            converted.content.contains(tag),
            "expected {tag} in:\n{}",
            converted.content
        );
    }
}

#[test]
fn converts_microseconds_to_milliseconds() {
    let note = note_json(json!({
        "createdTimestampUsec": 1690425909718000i64,
        "userEditedTimestampUsec": 1690864927360000i64,
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert_eq!(converted.ctime, 1690425909718);
    assert_eq!(converted.mtime, 1690864927360);
}

#[test]
fn drops_leftover_microseconds() {
    let note = note_json(json!({
        "createdTimestampUsec": 1690425909718123i64,
        "userEditedTimestampUsec": 1690864927360999i64,
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert_eq!(converted.ctime, 1690425909718);
    assert_eq!(converted.mtime, 1690864927360);
}

#[test]
fn unedited_note_uses_creation_time_for_both_timestamps() {
    let value = json!({
        "createdTimestampUsec": 1380575747483000i64,
        "userEditedTimestampUsec": 0,
    });
    assert!(has_valid_keep_timestamps(&value));
    let note = parse_keep_json(&value);
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert_eq!(converted.ctime, 1380575747483);
    assert_eq!(converted.mtime, converted.ctime);
}

#[test]
fn rejects_keep_data_without_valid_timestamps() {
    assert!(!has_valid_keep_timestamps(
        &json!({ "createdTimestampUsec": 1380575747483000i64 })
    ));
    assert!(!has_valid_keep_timestamps(
        &json!({ "createdTimestampUsec": 0, "userEditedTimestampUsec": 0 })
    ));
    assert!(!has_valid_keep_timestamps(
        &json!({ "createdTimestampUsec": 1380575747483000i64, "userEditedTimestampUsec": -1 })
    ));
}

#[test]
fn template_variables_offer_simple_list_values() {
    let note = note_json(json!({
        "textContent": "Raw note text",
        "listContent": [{ "text": "Raw checklist item", "isChecked": false }],
        "labels": [{ "name": "Recipes" }, { "name": "Later" }],
        "sharees": [{ "email": "owner@example.com", "isOwner": true, "type": "USER" }],
        "tasks": [{ "id": "task-1" }],
        "attachments": [{ "filePath": "drawing.png", "mimetype": "image/png" }],
        "annotations": [{ "url": "https://example.com/" }, { "title": "No URL" }],
    }));
    let variables = keep_template_variables(&note);
    assert_eq!(variables["labels"], json!(["Recipes", "Later"]));
    assert!(!variables.contains_key("labelNames"));
    assert_eq!(
        variables["sharees"],
        json!([{ "email": "owner@example.com", "isOwner": true, "type": "USER" }])
    );
    assert_eq!(
        variables["annotations"],
        json!([{ "url": "https://example.com/" }, { "title": "No URL" }])
    );
    assert!(!variables.contains_key("annotationUrls"));
    assert!(!variables.contains_key("tasks"));
    assert!(!variables.contains_key("taskIds"));
    assert!(!variables.contains_key("attachments"));
    assert!(!variables.contains_key("textContent"));
    assert!(!variables.contains_key("listContent"));
    assert!(!variables.contains_key("createdTimestampUsec"));
    assert!(!variables.contains_key("userEditedTimestampUsec"));
}

#[test]
fn formats_annotation_fallbacks_and_skips_empty_annotations() {
    let annotations = vec![
        KeepAnnotation::default(),
        KeepAnnotation {
            title: Some("Example [Docs]".into()),
            url: Some("https://example.com/docs".into()),
            ..Default::default()
        },
        KeepAnnotation {
            url: Some("https://example.com/path(with-parens)".into()),
            ..Default::default()
        },
        KeepAnnotation {
            description: Some("Only *a* description".into()),
            ..Default::default()
        },
    ];
    assert_eq!(
        format_annotations(Some(&annotations)),
        [
            "## Annotations",
            "",
            "- [Example \\[Docs\\]](<https://example.com/docs>)",
            "- <https://example.com/path(with-parens)>",
            "- Only \\*a\\* description",
        ]
        .join("\n")
    );
}

#[test]
fn strict_line_breaks_preserve_keep_line_endings() {
    let note = note_with_timestamps(json!({
        "textContent": "first\nsecond\n\nthird",
    }));
    let converted = convert_keep_note(&note, "note", true, &identity);
    assert!(converted
        .content
        .ends_with("\nfirst  \nsecond  \n  \nthird"));
}

#[test]
fn strict_line_breaks_skip_fenced_code() {
    let note = note_with_timestamps(json!({
        "textContentHtml": "<pre><code>const a = 1;\nconst b = 2;</code></pre>",
    }));
    let converted = convert_keep_note(&note, "note", true, &identity);
    assert!(converted
        .content
        .ends_with("\n```\nconst a = 1;\nconst b = 2;\n```"));
}

#[test]
fn only_normalizes_hashtags_that_match_exported_labels() {
    let text = [
            "#label with spaces and (#label.with.symbols), **#label.with.symbols**",
            "https://example.com/page#fragment https://example.com/#label.with.symbols issue#658 #ordinary:",
            "#label.with.symbols",
        ]
        .join("\n");
    assert_eq!(
            sanitize_tags(&text, &["label with spaces".into(), "label.with.symbols".into()]),
            [
                "#label-with-spaces and (#labelwithsymbols), **#labelwithsymbols**",
                "https://example.com/page#fragment https://example.com/#label.with.symbols issue#658 #ordinary:",
                "#labelwithsymbols",
            ]
            .join("\n")
        );
}

#[test]
fn rich_html_formatting_becomes_markdown() {
    let html = [
        "<h1>Heading</h1>",
        "<p>",
        "<span style=\"font-weight:700\">Bold</span>, ",
        "<span style=\"font-style:italic\">italic</span>, ",
        "<span style=\"text-decoration:underline\">underlined</span>, and ",
        "<span style=\"text-decoration:line-through\">struck</span>.",
        "</p>",
    ]
    .join("");
    let note = note_with_timestamps(json!({
        "textContent": "Bold, italic, underlined, and struck.",
        "textContentHtml": html,
    }));
    assert_eq!(
        format_keep_text(&note),
        [
            "# Heading",
            "",
            "**Bold**, _italic_, <u>underlined</u>, and ~~struck~~."
        ]
        .join("\n")
    );
}

#[test]
fn rich_html_wins_while_plain_text_stays_the_fallback() {
    let note = note_with_timestamps(json!({ "textContent": "plain" }));
    assert_eq!(format_keep_text(&note), "plain");

    let note = note_with_timestamps(json!({
        "textContent": "plain",
        "textContentHtml": "<p><strong>formatted</strong></p>",
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert!(converted.content.ends_with("\n**formatted**"));
}

#[test]
fn an_empty_plain_text_field_does_not_hide_the_html_body() {
    let note = note_with_timestamps(json!({
        "textContent": "",
        "textContentHtml": "<p>real body</p>",
    }));
    assert_eq!(format_keep_text(&note), "real body");
}

#[test]
fn falls_back_to_plain_text_when_the_html_has_no_body() {
    let note = note_with_timestamps(json!({
        "textContent": "fallback body",
        "textContentHtml": "<p><strong></strong></p>",
    }));
    assert_eq!(format_keep_text(&note), "fallback body");
}

#[test]
fn semantic_and_inherited_formatting_is_not_duplicated() {
    let html = [
        "<h1 style=\"font-weight:700\">Heading</h1>",
        "<p><b style=\"font-weight:bold\">bold</b> ",
        "<i style=\"font-style:italic\">italic</i> ",
        "<s style=\"text-decoration:line-through\">struck</s></p>",
        "<p><span style=\"font-weight:700\">a<span style=\"font-weight:700\">b</span></span></p>",
    ]
    .join("");
    let note = note_with_timestamps(json!({ "textContentHtml": html }));
    assert_eq!(
        format_keep_text(&note),
        [
            "# Heading",
            "",
            "**bold** _italic_ ~~struck~~",
            "",
            "**ab**"
        ]
        .join("\n")
    );
}

#[test]
fn rich_html_wins_when_it_preserves_structures_the_plain_text_lacks() {
    let note = note_with_timestamps(json!({
        "textContent": "Quote\nExample",
        "textContentHtml": "<blockquote>Quote</blockquote><p><a href=\"https://example.com\">Example</a></p>",
    }));
    assert_eq!(
        format_keep_text(&note),
        "> Quote\n\n[Example](https://example.com)"
    );
}

#[test]
fn bare_autolinks_stay_plain_while_named_links_survive() {
    let note = note_with_timestamps(json!({
        "textContent": "Recipe https://example.com/soup",
        "textContentHtml": "<p>Recipe <a href=\"https://example.com/soup\">https://example.com/soup</a></p>",
    }));
    assert_eq!(format_keep_text(&note), "Recipe https://example.com/soup");

    let note = note_with_timestamps(json!({
        "textContent": "Recipe",
        "textContentHtml": "<p><a href=\"https://example.com/soup\">Recipe</a></p>",
    }));
    assert_eq!(
        format_keep_text(&note),
        "[Recipe](https://example.com/soup)"
    );
}

#[test]
fn rich_text_in_checklist_items_converts() {
    let note = note_with_timestamps(json!({
        "listContent": [
            { "textHtml": "<p><span style=\"font-weight:700\">rich item</span></p>", "isChecked": false },
            { "text": "plain item", "isChecked": true },
        ],
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert!(converted
        .content
        .ends_with("\n\n- [ ] **rich item**\n- [X] plain item"));
}

const ITEM_HTML: &str =
    "<p><b>first</b></p><h1><span style=\"font-weight:700\">second</span></h1><h2>third</h2>";

#[test]
fn every_rich_block_stays_inside_its_item() {
    let note = note_with_timestamps(json!({
        "listContent": [{
            "textHtml": ITEM_HTML,
            "isChecked": false,
        }],
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert!(converted
        .content
        .ends_with("\n\n- [ ] **first**<br>**second**<br>third"));
}

#[test]
fn literal_hash_prefixed_text_survives_in_rich_checklist_items() {
    let note = note_with_timestamps(json!({
        "listContent": [{
            "textHtml": "<p># not a heading</p>",
            "isChecked": false,
        }],
    }));
    let converted = convert_keep_note(&note, "note", false, &identity);
    assert!(converted.content.ends_with("\n\n- [ ] # not a heading"));
}

#[test]
fn styled_void_elements_add_no_empty_markers() {
    let note = note_with_timestamps(json!({
        "textContentHtml": "<p><img src=\"image.png\" style=\"font-weight:700\"></p>",
    }));
    assert_eq!(format_keep_text(&note), "![](image.png)");
}

#[test]
fn semantic_underline_is_preserved() {
    let note = note_with_timestamps(json!({
        "textContentHtml": "<p><u>underlined</u></p>",
    }));
    assert_eq!(format_keep_text(&note), "<u>underlined</u>");
}

fn identity(path: &str) -> String {
    path.to_string()
}

#[test]
fn attachments_become_embed_links_through_the_resolver() {
    let note = note_with_timestamps(json!({
        "attachments": [
            { "filePath": "drawing.png", "mimetype": "image/png" },
            { "filePath": "voice.3gp", "mimetype": "audio/3gpp" },
        ],
    }));
    let converted = convert_keep_note(&note, "note", false, &|path| format!("Media/{path}"));
    assert!(converted
        .content
        .ends_with("\n\n![[Media/drawing.png]]![[Media/voice.3gp]]"));
}

/// The label-by-label scan `sanitize_tags_prepared` replaced (quadratic in
/// items x labels). The indexed lookup must give the same output.
fn sanitize_tags_reference(text: &str, labels: &[String]) -> String {
    let prepared = prepare_labels(labels);
    if !text.contains('#') {
        return text.to_string();
    }
    let mut out = text.to_string();
    for label in &prepared.ordered {
        if out.contains(label.as_str()) {
            out = replace_label_mentions(&out, label);
        }
    }
    out
}

#[test]
fn indexed_label_lookup_matches_the_label_by_label_scan() {
    let labels: Vec<String> = [
        "a", "ab", "abc", "x.y", "xy", "a b", "a-b", "é", "#h", "l1", "l10",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let texts = [
        "#a #ab #abc #abcd",
        "#x.y then #xy",          // the first rewrite yields `#xy`
        "#a b and #a-b",          // same length, input order decides
        "\\#ab escaped, #é, ##h", // escaped hash, multibyte, label holding `#`
        "issue#a url/#ab (#abc) **#x.y**",
        "#l1 #l10 #l100",
        "no hashtag here",
        "#",
        "trailing #",
    ];
    for text in texts {
        assert_eq!(
            sanitize_tags(text, &labels),
            sanitize_tags_reference(text, &labels),
            "{text:?}"
        );
    }
}
