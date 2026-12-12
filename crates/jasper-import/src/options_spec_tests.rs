use super::*;
use serde_json::json;

/// The module source that parses each format's options. Every declared
/// key must appear in it as a string literal (`"key"`), so renaming a key
/// in the importer without updating the spec fails here.
fn parsing_source(id: FormatId) -> &'static str {
    match id {
        FormatId::AirtableApi => include_str!("formats/airtable_api/mod.rs"),
        FormatId::AppleJournal => include_str!("formats/apple_journal/mod.rs"),
        FormatId::AppleNotes => include_str!("formats/apple_notes/mod.rs"),
        FormatId::Bear => include_str!("formats/bear/mod.rs"),
        FormatId::Csv => include_str!("formats/csv/mod.rs"),
        FormatId::EvernoteEnex => include_str!("formats/evernote_enex/metadata.rs"),
        FormatId::Html => include_str!("formats/html.rs"),
        FormatId::KeepJson => include_str!("formats/keep_json.rs"),
        FormatId::Logseq => include_str!("formats/logseq/mod.rs"),
        FormatId::MarkdownFolder => include_str!("formats/markdown_folder.rs"),
        FormatId::Notion => include_str!("formats/notion/mod.rs"),
        FormatId::NotionApi => include_str!("formats/notion_api/mod.rs"),
        FormatId::OneNoteFile => include_str!("formats/onenote_file/mod.rs"),
        FormatId::OneNote => include_str!("formats/onenote/mod.rs"),
        FormatId::RoamJson => include_str!("formats/roam_json/mod.rs"),
        FormatId::SamsungNotes => include_str!("formats/samsung_notes/mod.rs"),
        FormatId::Textbundle => include_str!("formats/textbundle.rs"),
        FormatId::Tomboy => include_str!("formats/tomboy.rs"),
    }
}

#[test]
fn every_declared_key_is_read_by_its_importer() {
    for id in FormatId::all() {
        let spec = spec_for(*id);
        let src = parsing_source(*id);
        // Formats that read no options, or read under their own id via
        // `FormatId::X.id()`, need not spell the key as a literal.
        let key_ok = spec.options.is_empty()
            || spec.options_key == id.id()
            || src.contains(&format!("\"{}\"", spec.options_key));
        assert!(
            key_ok,
            "{}: options key {:?} not found in source",
            id.id(),
            spec.options_key
        );
        for opt in spec.options {
            let leaf = opt.key.rsplit('.').next().unwrap();
            assert!(
                src.contains(&format!("\"{leaf}\"")),
                "{}: option {:?} not found in source",
                id.id(),
                opt.key
            );
        }
    }
}

#[test]
fn api_formats_need_a_token_and_no_source() {
    for id in FormatId::all() {
        let spec = spec_for(*id);
        assert_eq!(spec.requires_token, spec.picks.is_empty(), "{}", id.id());
    }
}

#[test]
fn validates_and_nests_dotted_keys() {
    let input = json!({
        "skipWebClips": true,
        "nestedTags.replaceSpaceWith": "_",
    });
    let out = validate_format_options(FormatId::EvernoteEnex, input.as_object().unwrap()).unwrap();
    assert_eq!(
        serde_json::Value::Object(out),
        json!({"skipWebClips": true, "nestedTags": {"replaceSpaceWith": "_"}})
    );
}

#[test]
fn nested_result_is_read_by_the_importer() {
    // End to end: what validation produces is what the importer parses.
    let input = json!({"importArchived": true});
    let nested = validate_format_options(FormatId::KeepJson, input.as_object().unwrap()).unwrap();
    let mut opts = crate::ImportOptions::default();
    opts.format_options.insert(
        spec_for(FormatId::KeepJson).options_key.into(),
        serde_json::Value::Object(nested),
    );
    let map = opts.options_for("keep");
    assert!(crate::ImportOptions::bool_option(
        &map,
        "importArchived",
        false
    ));
}

#[test]
fn rejects_bad_input() {
    let cases = [
        (FormatId::KeepJson, json!({"nope": true})),
        (FormatId::KeepJson, json!({"importArchived": "yes"})),
        (FormatId::Tomboy, json!({"keepTitle": "sometimes"})),
        (FormatId::Html, json!({"attachmentSizeLimit": -1})),
        (
            FormatId::Csv,
            json!({"locationTemplate": "x".repeat(MAX_TEXT_OPTION_LEN + 1)}),
        ),
        // The token is injected by the host, never accepted from the UI.
        (FormatId::NotionApi, json!({"token": "secret"})),
    ];
    for (id, input) in cases {
        assert!(
            validate_format_options(id, input.as_object().unwrap()).is_err(),
            "{} accepted {input}",
            id.id()
        );
    }
}

#[test]
fn serializes_for_hosts() {
    let v = serde_json::to_value(spec_for(FormatId::Tomboy)).unwrap();
    assert_eq!(v["optionsKey"], "tomboy");
    assert_eq!(v["options"][1]["key"], "keepTitle");
    assert_eq!(v["options"][1]["type"], "choice");
    assert_eq!(v["picks"], json!(["file", "folder"]));
}
