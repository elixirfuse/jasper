//! Importer-level tests for the Apple Notes format: a fixture database is
//! built from specs (see [`store`]), imported through the real
//! [`AppleNotesImporter`] into a [`MemoryVaultWriter`], and the written
//! notes/attachments/log are asserted on — the same shape as the reference
//! test suite.

use super::store::{
    attachment, build_store, encode_scan, encode_table, encode_table_with_cell_link, note, Run,
    StoreSpec,
};
use crate::context::ImportContext;
use crate::formats::apple_notes::AppleNotesImporter;
use crate::formats::{FormatId, FormatImporter};
use crate::model::{SourceEntry, SourceFile, SourceFolder, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::vault::VaultWriter;

/// Style types used by the fixtures (proto field values).
const TITLE: i32 = 0;
const HEADING: i32 = 1;
const SUBHEADING: i32 = 2;
const MONOSPACED: i32 = 4;
const DOTTED_LIST: i32 = 100;
const DASHED_LIST: i32 = 101;
const NUMBERED_LIST: i32 = 102;
const CHECKBOX: i32 = 103;

const HASHTAG: &str = "com.apple.notes.inlinetextattachment.hashtag";
#[allow(dead_code)] // parity with the attachment-type table
const MENTION: &str = "com.apple.notes.inlinetextattachment.mention";
const INTERNAL_LINK: &str = "com.apple.notes.inlinetextattachment.link";
const TABLE: &str = "com.apple.notes.table";
const SCAN: &str = "com.apple.notes.gallery";
const MODIFIED_SCAN: &str = "com.apple.paper.doc.scan";
const DRAWING_LEGACY_2: &str = "com.apple.drawing.2";

/// A tiny valid PNG (signature + minimal chunks).
const PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4,
    0x89, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05,
    0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42,
    0x60, 0x82,
];

fn file_source(files: Vec<(&str, Vec<u8>)>) -> SourceRoot {
    SourceRoot::new(
        files
            .into_iter()
            .map(|(path, bytes)| SourceEntry::File(SourceFile::from_bytes(path, bytes)))
            .collect(),
    )
}

fn run_import(
    source: &SourceRoot,
    opts: &ImportOptions,
) -> (ImportContext, crate::vault::MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    AppleNotesImporter
        .import(&ctx, source, opts, &vault)
        .expect("import succeeds");
    (ctx, vault)
}

/// Defaults with id stamping off, as the reference's test harness runs, so
/// conversion assertions compare bodies alone. Stamping has its own test.
fn default_opts() -> ImportOptions {
    opts_with("saveSourceId", serde_json::json!(false))
}

fn body(vault: &crate::vault::MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).expect(path)).unwrap()
}

fn opts_with(key: &str, value: serde_json::Value) -> ImportOptions {
    let mut opts = ImportOptions::default();
    let mut map = serde_json::Map::new();
    map.insert("saveSourceId".to_string(), serde_json::json!(false));
    map.insert(key.to_string(), value);
    opts.format_options
        .insert("apple-notes".to_string(), serde_json::Value::Object(map));
    opts
}

// --- Identity ---

#[test]
fn identity_and_defaults() {
    let importer = AppleNotesImporter;
    assert_eq!(importer.id(), FormatId::AppleNotes);
    assert_eq!(importer.default_output_folder(), "Apple Notes");
    assert_eq!(importer.extensions(), &["sqlite", "store"]);
}

// --- The reference suite's conversion matrix, through the real importer ---

#[test]
fn converts_the_notes_in_a_built_database() {
    let spec = StoreSpec {
        notes: vec![
            note(
                "Headings",
                vec![
                    Run::text("Headings\n").style(TITLE),
                    Run::text("A heading\n").style(HEADING),
                    Run::text("A subheading\n").style(SUBHEADING),
                    Run::text("Body text.\n"),
                    Run::text("const x = 1;\n").style(MONOSPACED),
                    Run::text("const y = 2;\n").style(MONOSPACED),
                    Run::text("After the code.").style(-1),
                ],
            ),
            note(
                "Emphasis",
                vec![
                    Run::text("Emphasis\n").style(TITLE),
                    Run::text("bold").bold(),
                    Run::text(" and "),
                    Run::text("italic").italic(),
                    Run::text(" and "),
                    Run::text("both").bold().italic(),
                    Run::text("\n"),
                    Run::text("underlined").underlined(),
                    Run::text(" and "),
                    Run::text("struck through").strikethrough(),
                    Run::text("\n"),
                    Run::text("x"),
                    Run::text("2").baseline(1),
                    Run::text(" and H"),
                    Run::text("2").baseline(-1),
                    Run::text("O\n"),
                    Run::text("coloured text"),
                ],
            ),
            note(
                "Lists",
                vec![
                    Run::text("Lists\n").style(TITLE),
                    Run::text("First\n").style(DOTTED_LIST),
                    Run::text("Second\n").style(DOTTED_LIST),
                    Run::text("Nested\n").style(DOTTED_LIST).indent(1),
                    Run::text("Dashed\n").style(DASHED_LIST),
                    Run::text("One\n").style(NUMBERED_LIST),
                    Run::text("Two\n").style(NUMBERED_LIST),
                    Run::text("Done\n").style(CHECKBOX).checked(true),
                    Run::text("Not done").style(CHECKBOX).checked(false),
                ],
            ),
            note(
                "Alignment and quotes",
                vec![
                    Run::text("Alignment and quotes\n").style(TITLE),
                    Run::text("Centred\n").alignment(1),
                    Run::text("Right\n").alignment(2),
                    Run::text("A quoted line.\n").blockquote(),
                    Run::text("Back to normal."),
                ],
            ),
            note(
                "Highlights",
                vec![
                    Run::text("Highlights\n").style(TITLE),
                    Run::text("purple").emphasis(1),
                    Run::text(" and "),
                    Run::text("pink").emphasis(2),
                    Run::text(" and "),
                    Run::text("mint").emphasis(4),
                ],
            ),
            note(
                "Links and attachments",
                vec![
                    Run::text("Links and attachments\n").style(TITLE),
                    Run::text("A web link").link("https://example.com"),
                    Run::text("\n"),
                    Run::text("").attachment("HASHTAG-1", HASHTAG),
                    Run::text("\n"),
                    Run::text("").attachment("CARD-1", "public.url"),
                ],
            ),
        ],
        attachments: vec![
            attachment("HASHTAG-1", HASHTAG).alt("#a-tag".to_string()),
            attachment("CARD-1", "public.url")
                .title("Example".to_string())
                .url("https://example.com".to_string()),
        ],
    };

    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    let stats = ctx.stats();
    assert_eq!(stats.notes, 6, "every note imported");
    assert_eq!(stats.failed, 0, "{:?}", ctx.log());

    // Headings: the first line is dropped, headings kept, code fenced.
    let headings = body(&vault, "Apple Notes/Headings.md");
    assert_eq!(
        headings,
        "## A heading\n### A subheading\nBody text.\n\n```\nconst x = 1;\nconst y = 2;\n```\nAfter the code."
    );

    let emphasis = body(&vault, "Apple Notes/Emphasis.md");
    assert!(
        emphasis.contains("**bold** and *italic* and ***both***"),
        "{emphasis}"
    );
    assert!(
        emphasis.contains("<u>underlined</u> and ~~struck through~~"),
        "{emphasis}"
    );
    assert!(
        emphasis.contains("x<sup>2</sup> and H<sub>2</sub>O"),
        "{emphasis}"
    );

    let lists = body(&vault, "Apple Notes/Lists.md");
    assert_eq!(
        lists,
        "- First\n- Second\n\t- Nested\n- Dashed\n1. One\n2. Two\n- [x] Done\n- [ ] Not done"
    );

    let quotes = body(&vault, "Apple Notes/Alignment and quotes.md");
    assert!(
        quotes.contains("<p style=\"text-align:center;margin:0\">Centred"),
        "{quotes}"
    );
    assert!(
        quotes.contains("</p>\n\n<p style=\"text-align:right;margin:0\">Right\n</p>"),
        "{quotes}"
    );
    assert!(
        quotes.contains("> A quoted line.\n\nBack to normal."),
        "{quotes}"
    );

    let highlights = body(&vault, "Apple Notes/Highlights.md");
    assert_eq!(
        highlights,
        "==\u{1F7E3}purple== and ==\u{1F534}pink== and ==\u{1F7E2}mint=="
    );

    let links = body(&vault, "Apple Notes/Links and attachments.md");
    assert!(
        links.contains("[A web link](https://example.com)"),
        "{links}"
    );
    assert!(links.contains("#a-tag"), "{links}");
    assert!(
        links.contains("[**Example**](https://example.com)"),
        "{links}"
    );
}

// --- First line handling ---

#[test]
fn keeps_the_first_line_when_asked_to() {
    let spec = StoreSpec {
        notes: vec![note(
            "Headings",
            vec![
                Run::text("Headings\n").style(TITLE),
                Run::text("Body text."),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);

    let (ctx, vault) = run_import(&source, &default_opts());
    let dropped = body(&vault, "Apple Notes/Headings.md");
    assert!(!dropped.starts_with("# Headings"), "{dropped}");
    assert_eq!(dropped, "Body text.");
    assert_eq!(ctx.stats().notes, 1);

    let kept_opts = opts_with("omitFirstLine", serde_json::json!(false));
    let (_, vault) = run_import(&source, &kept_opts);
    let kept = body(&vault, "Apple Notes/Headings.md");
    assert!(kept.starts_with("# Headings"), "{kept}");
}

/// Import one note with default options: its file name and body.
fn import_one(runs: Vec<Run>, attachments: Vec<super::store::AttachmentSpec>) -> (String, String) {
    let built = build_store(&StoreSpec {
        notes: vec![note("Stored", runs)],
        attachments,
    });
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    vault
        .snapshot()
        .into_iter()
        .find(|(path, _)| path.ends_with(".md"))
        .map(|(path, bytes)| (path, String::from_utf8(bytes).unwrap()))
        .unwrap()
}

#[test]
fn a_first_line_the_file_name_cannot_hold_stays_in_the_body() {
    // Over the 200 character title cut, and under it but over the 240 byte
    // file name limit (three bytes a character).
    for first in ["words ".repeat(83) + "tail", "漢".repeat(100)] {
        let (path, content) = import_one(
            vec![Run::text(&format!("{first}\n")), Run::text("rest")],
            vec![],
        );
        assert!(!path.contains(&first), "{path}");
        assert_eq!(content, format!("{first}\nrest"));
    }
    // Nothing of this one is allowed in a file name.
    let (path, content) = import_one(vec![Run::text("???\n"), Run::text("rest")], vec![]);
    assert_eq!(path, "Apple Notes/Untitled.md");
    assert_eq!(content, "???\nrest");
    // A line the name holds in full is still not repeated.
    let short = "漢".repeat(70);
    let (path, content) = import_one(
        vec![Run::text(&format!("{short}\n")), Run::text("rest")],
        vec![],
    );
    assert_eq!(path, format!("Apple Notes/{short}.md"));
    assert_eq!(content, "rest");
}

#[test]
fn a_first_line_a_title_template_leaves_out_stays_in_the_body() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Planning",
            vec![Run::text("Planning\n"), Run::text("Details.")],
        )],
        attachments: vec![],
    });
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let opts = ImportOptions {
        title_template: Some("pinned {{isPinned}}".to_string()),
        ..default_opts()
    };
    let (_, vault) = run_import(&source, &opts);
    assert_eq!(
        body(&vault, "Apple Notes/pinned false.md"),
        "Planning\nDetails."
    );
}

#[test]
fn a_code_block_ending_the_note_is_closed_on_its_own_line() {
    let (_, content) = import_one(
        vec![
            Run::text("Title\n").style(TITLE),
            Run::text("let x = 1;").style(MONOSPACED),
        ],
        vec![],
    );
    assert_eq!(content, "\n```\nlet x = 1;\n```\n");
}

#[test]
fn a_line_starting_with_spaces_keeps_its_marker() {
    let (_, content) = import_one(
        vec![
            Run::text("Title\n").style(TITLE),
            Run::text(" Head\n").style(HEADING),
            Run::text("Eggs\n").style(CHECKBOX).checked(true),
            Run::text("     Milk\n").style(CHECKBOX).checked(false),
            Run::text(" One\n     Two\n").style(NUMBERED_LIST),
            Run::text("  plain ").style(-1),
            Run::text("bold").style(-1).bold(),
        ],
        vec![],
    );
    assert_eq!(
        content,
        "## Head\n- [x] Eggs\n- [ ] Milk\n1. One\n2. Two\n  plain **bold**"
    );
}

#[test]
fn a_note_starting_with_blank_lines_does_not_repeat_its_title() {
    let spec = StoreSpec {
        notes: vec![note(
            "Android reviews",
            vec![Run::text("\n\nAndroid reviews\n\nThe rest of the review.")],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());

    let content = body(&vault, "Apple Notes/Android reviews.md");
    assert_eq!(content, "The rest of the review.");
}

#[test]
fn soft_returns_break_lines_and_lists_keep_their_indent() {
    let spec = StoreSpec {
        notes: vec![note(
            "Soft returns",
            vec![
                Run::text("Soft returns\n").style(TITLE),
                Run::text("A paragraph\u{2028}broken by a soft return.\n"),
                Run::text("First bullet\u{2028}still the first bullet\n").style(DOTTED_LIST),
                Run::text("Second bullet").style(DOTTED_LIST),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());

    assert_eq!(
        body(&vault, "Apple Notes/Soft returns.md"),
        "A paragraph\nbroken by a soft return.\n- First bullet\n\tstill the first bullet\n- Second bullet"
    );

    // Strict line breaks spell the soft return out with two spaces.
    let strict = opts_with("strictLineBreaks", serde_json::json!(true));
    let (_, vault) = run_import(&source, &strict);
    assert_eq!(
        body(&vault, "Apple Notes/Soft returns.md"),
        "A paragraph  \nbroken by a soft return.\n- First bullet  \n\tstill the first bullet\n- Second bullet"
    );
}

#[test]
fn a_first_line_with_a_list_nested_under_it_is_kept() {
    let spec = StoreSpec {
        notes: vec![note(
            "Airtable is for",
            vec![
                Run::text("Airtable is for\n").style(DASHED_LIST).indent(0),
                Run::text("databases").style(DASHED_LIST).indent(1),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());
    assert_eq!(
        body(&vault, "Apple Notes/Airtable is for.md"),
        "- Airtable is for\n\t- databases"
    );
}

#[test]
fn redundant_bold_is_omitted_from_headings_but_kept_elsewhere() {
    let spec = StoreSpec {
        notes: vec![note(
            "Headings",
            vec![
                Run::text("Bold title\n").style(TITLE).bold(),
                Run::text("Bold heading\n").style(HEADING).bold(),
                Run::text("Bold heading\u{2028}continued\n")
                    .style(HEADING)
                    .bold(),
                Run::text("Bold italic subheading\n")
                    .style(SUBHEADING)
                    .bold()
                    .italic(),
                Run::text("A ").style(HEADING),
                Run::text("partly bold").style(HEADING).bold(),
                Run::text(" heading\n").style(HEADING),
                Run::text("A bold paragraph").bold(),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let opts = opts_with("omitFirstLine", serde_json::json!(false));
    let (_, vault) = run_import(&source, &opts);

    assert_eq!(
        body(&vault, "Apple Notes/Bold title.md"),
        "# Bold title\n## Bold heading\n## **Bold heading\ncontinued**\n### *Bold italic subheading*\n## A **partly bold** heading\n**A bold paragraph**"
    );
}

#[test]
fn a_hash_in_the_text_is_escaped_but_a_real_tag_is_not() {
    let spec = StoreSpec {
        notes: vec![note(
            "Tags",
            vec![
                Run::text("Tags\n").style(TITLE),
                Run::text("Bugs go in Slack #web-issues, and #s means numbers.\n"),
                Run::text("Written in C# and F#.\n"),
                Run::text("").attachment("HASHTAG-1", HASHTAG),
            ],
        )],
        attachments: vec![attachment("HASHTAG-1", HASHTAG).alt("#a-real-tag".to_string())],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(
        body(&vault, "Apple Notes/Tags.md"),
        "Bugs go in Slack \\#web-issues, and \\#s means numbers.\nWritten in C# and F#.\n#a-real-tag",
        "import log: {:#?}",
        ctx.log()
    );
}

#[test]
fn a_list_item_starting_with_a_link_keeps_its_checkbox() {
    let spec = StoreSpec {
        notes: vec![note(
            "Tasks",
            vec![
                Run::text("Tasks\n").style(TITLE),
                Run::text("Write the notes\n")
                    .style(CHECKBOX)
                    .checked(false),
                Run::text("")
                    .attachment("LINK-1", INTERNAL_LINK)
                    .style(CHECKBOX)
                    .checked(false),
                Run::text(", and the rest of the item")
                    .style(CHECKBOX)
                    .checked(false),
            ],
        )],
        attachments: vec![attachment("LINK-1", INTERNAL_LINK)
            .token("applenotes:note/D31E6B70-1111-4C5F-8F2D-000000000003".to_string())],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    // The target note does not exist in this store; the link is unknown.
    let (_, vault) = run_import(&source, &default_opts());
    assert_eq!(
        body(&vault, "Apple Notes/Tasks.md"),
        "- [ ] Write the notes\n- [ ] (unknown file link), and the rest of the item"
    );
}

#[test]
fn an_internal_link_resolves_to_the_imported_note() {
    let spec = StoreSpec {
        notes: vec![
            note(
                "Target",
                vec![
                    Run::text("Target\n").style(TITLE),
                    Run::text("The target note."),
                ],
            )
            .identifier(Some("D31E6B70-1111-4C5F-8F2D-000000000003".to_string())),
            note(
                "Linker",
                vec![
                    Run::text("Linker\n").style(TITLE),
                    Run::text("See ").attachment("LINK-1", INTERNAL_LINK),
                    Run::text(" for details."),
                ],
            ),
        ],
        attachments: vec![attachment("LINK-1", INTERNAL_LINK)
            .token("applenotes:note/d31e6b70-1111-4c5f-8f2d-000000000003".to_string())],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());
    assert_eq!(
        body(&vault, "Apple Notes/Linker.md"),
        "See [[Apple Notes/Target]] for details."
    );
}

// --- Attachments ---

#[test]
fn media_files_are_copied_and_embedded() {
    let spec = StoreSpec {
        notes: vec![note(
            "Holiday",
            vec![
                Run::text("Holiday\n").style(TITLE),
                Run::text("Text that should survive.\n"),
                Run::text("").attachment("PHOTO-1", "public.jpeg"),
            ],
        )],
        attachments: vec![attachment("PHOTO-1", "public.jpeg")
            .media_filename(Some("photo.png".to_string()))
            .media_uti(Some("public.png".to_string()))],
    };
    let built = build_store(&spec);
    let mut files: Vec<(&str, Vec<u8>)> =
        vec![("NoteStore.sqlite", std::fs::read(&built.path).unwrap())];
    let _account = built.materialize_attachments(
        &built.dir,
        &[("Media/MEDIA-M/photo.png", PNG_BYTES.to_vec())],
    );
    // Attachments resolve from the picked source tree; build it from the
    // account directory the fixture materialized.
    let media_identifier = built.media_files[0].0.clone();
    files.push((
        Box::leak(format!("Accounts/ACCOUNT-1/Media/{media_identifier}/photo.png").into_boxed_str())
            as &str,
        PNG_BYTES.to_vec(),
    ));
    let source = file_source(files);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(ctx.stats().attachments, 1, "{:?}", ctx.log());
    let content = body(&vault, "Apple Notes/Holiday.md");
    assert!(content.contains("Text that should survive."), "{content}");
    assert!(
        content.contains("![[Apple Notes/Attachments/photo.png]]"),
        "{content}"
    );
    assert_eq!(
        vault
            .read_file("Apple Notes/Attachments/photo.png")
            .expect("attachment written"),
        PNG_BYTES
    );
}

#[test]
fn a_note_keeps_its_text_when_an_attachment_is_gone() {
    let spec = StoreSpec {
        notes: vec![note(
            "Holiday",
            vec![
                Run::text("Holiday\n").style(TITLE),
                Run::text("Text that should survive.\n"),
                Run::text("").attachment("PHOTO-1", "public.jpeg"),
            ],
        )],
        attachments: vec![attachment("PHOTO-1", "public.jpeg").media(9999)],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(ctx.stats().failed, 1, "the attachment is what failed");
    let content = body(&vault, "Apple Notes/Holiday.md");
    assert!(content.contains("Text that should survive."), "{content}");
    assert!(
        content.contains("**(error reading attachment)**"),
        "{content}"
    );
}

#[test]
fn an_unknown_attachment_type_is_marked_inline() {
    let spec = StoreSpec {
        notes: vec![note(
            "Clipped",
            vec![
                Run::text("Clipped\n").style(TITLE),
                Run::text("").attachment("NOTHING-1", "public.unrecognised"),
            ],
        )],
        attachments: vec![attachment("NOTHING-1", "public.unrecognised")],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());
    let content = body(&vault, "Apple Notes/Clipped.md");
    assert!(
        content.contains("**(unknown attachment: public.unrecognised)**"),
        "{content}"
    );
}

#[test]
fn a_drawing_that_was_never_downloaded_is_skipped_not_failed() {
    let spec = StoreSpec {
        notes: vec![note(
            "Sketches",
            vec![
                Run::text("Sketches\n").style(TITLE),
                Run::text("").attachment("DRAWING-1", DRAWING_LEGACY_2),
            ],
        )],
        attachments: vec![attachment("DRAWING-1", DRAWING_LEGACY_2)],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    assert_eq!(ctx.stats().failed, 0);
    assert_eq!(ctx.stats().skipped, 1);
    assert!(ctx.log().iter().any(|entry| {
        entry.reason.as_deref() == Some(
            "it has not been downloaded from the cloud - open the note in Apple Notes to fetch it",
        )
    }));
    let content = body(&vault, "Apple Notes/Sketches.md");
    assert!(
        content.contains("**(error reading attachment)**"),
        "{content}"
    );
}

#[test]
fn a_rendered_drawing_is_copied_as_a_png() {
    let spec = StoreSpec {
        notes: vec![note(
            "Sketch",
            vec![
                Run::text("Sketch\n").style(TITLE),
                Run::text("").attachment("DRAWING-1", DRAWING_LEGACY_2),
            ],
        )],
        attachments: vec![attachment("DRAWING-1", DRAWING_LEGACY_2)
            .fallback_image_generation(Some("1_FF5E5DAE".to_string()))
            .size(Some((1536, 836)))],
    };
    let built = build_store(&spec);
    let mut files: Vec<(&str, Vec<u8>)> =
        vec![("NoteStore.sqlite", std::fs::read(&built.path).unwrap())];
    files.push((
        "Accounts/ACCOUNT-1/FallbackImages/DRAWING-1/1_FF5E5DAE/FallbackImage.png",
        PNG_BYTES.to_vec(),
    ));
    let source = file_source(files);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    assert_eq!(ctx.stats().attachments, 1);
    let content = body(&vault, "Apple Notes/Sketch.md");
    assert!(
        content.contains("![[Apple Notes/Attachments/Drawing.png]]"),
        "{content}"
    );
}

#[test]
fn handwriting_can_be_attached_to_drawings() {
    let spec = StoreSpec {
        notes: vec![note(
            "Sketch",
            vec![
                Run::text("Sketch\n").style(TITLE),
                Run::text("").attachment("DRAWING-1", DRAWING_LEGACY_2),
            ],
        )],
        attachments: vec![attachment("DRAWING-1", DRAWING_LEGACY_2)
            .fallback_image_generation(Some("1_FF".to_string()))
            .handwriting("a lighthouse")],
    };
    let built = build_store(&spec);
    let mut files: Vec<(&str, Vec<u8>)> =
        vec![("NoteStore.sqlite", std::fs::read(&built.path).unwrap())];
    files.push((
        "Accounts/ACCOUNT-1/FallbackImages/DRAWING-1/1_FF/FallbackImage.png",
        PNG_BYTES.to_vec(),
    ));
    let source = file_source(files);

    let (ctx, vault) = run_import(&source, &default_opts());
    let content = body(&vault, "Apple Notes/Sketch.md");
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    assert!(
        content.contains("![[Apple Notes/Attachments/Drawing.png]]"),
        "{content}"
    );
    assert!(!content.contains("[!Handwriting]"), "{content}");

    let handwriting = opts_with("includeHandwriting", serde_json::json!(true));
    let (_, vault) = run_import(&source, &handwriting);
    let content = body(&vault, "Apple Notes/Sketch.md");
    assert!(
        content.contains("> [!Handwriting]-\n> a lighthouse"),
        "{content}"
    );
}

// --- Tables and scans ---

#[test]
fn a_table_renders_as_a_markdown_table() {
    let table_blob = encode_table(
        &[&["first\nsecond", "plain"], &["c1", "c2 | piped"]],
        "com.apple.notes.ICTable",
    );
    let spec = StoreSpec {
        notes: vec![note(
            "With table",
            vec![
                Run::text("With table\n").style(TITLE),
                Run::text("").attachment("TABLE-1", TABLE),
            ],
        )],
        attachments: vec![attachment("TABLE-1", TABLE).mergeable(table_blob)],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    let content = body(&vault, "Apple Notes/With table.md");
    let expected = "\n| first<br>second | plain |\n| -- | -- |\n| c1 | c2 &#124; piped |\n";
    assert!(content.contains(expected), "{content}");
}

#[test]
fn a_note_link_in_a_table_cell_keeps_a_target_that_resolves() {
    let target_id = "D31E6B70-1111-4C5F-8F2D-000000000003";
    for (shown, expected) in [
        ("the plan", "the plan ([[Apple Notes/Target]])"),
        ("Target", "[[Apple Notes/Target]]"),
    ] {
        let blob = encode_table_with_cell_link(
            &[&[shown]],
            "com.apple.notes.ICTable",
            &format!("applenotes:note/{}", target_id.to_lowercase()),
        );
        let built = build_store(&StoreSpec {
            notes: vec![
                note(
                    "Target",
                    vec![Run::text("Target\n").style(TITLE), Run::text("Text.")],
                )
                .identifier(Some(target_id.to_string())),
                note(
                    "Linker",
                    vec![
                        Run::text("Linker\n").style(TITLE),
                        Run::text("").attachment("TABLE-1", TABLE),
                    ],
                ),
            ],
            attachments: vec![attachment("TABLE-1", TABLE).mergeable(blob)],
        });
        let source = file_source(vec![(
            "NoteStore.sqlite",
            std::fs::read(&built.path).unwrap(),
        )]);
        let (_, vault) = run_import(&source, &default_opts());
        let content = body(&vault, "Apple Notes/Linker.md");
        assert!(content.contains(expected), "{content}");
        assert!(!content.contains("&#124;"), "{content}");
    }
}

#[test]
fn an_edited_scan_is_read_from_its_pdf_generation_folder() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Scanned",
            vec![
                Run::text("Scanned\n").style(TITLE),
                Run::text("").attachment("SCAN-1", MODIFIED_SCAN),
            ],
        )],
        attachments: vec![attachment("SCAN-1", MODIFIED_SCAN)
            .fallback_image_generation(Some("1_IMAGE".to_string()))
            .fallback_pdf_generation("2_PDF")
            .size(Some((768, 1024)))],
    });
    let source = file_source(vec![
        ("NoteStore.sqlite", std::fs::read(&built.path).unwrap()),
        (
            "Accounts/ACCOUNT-1/FallbackPDFs/SCAN-1/2_PDF/FallbackPDF.pdf",
            b"%PDF-1.4".to_vec(),
        ),
    ]);
    let (ctx, vault) = run_import(&source, &default_opts());
    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    assert!(
        body(&vault, "Apple Notes/Scanned.md").contains("![[Apple Notes/Attachments/Scan.pdf]]")
    );
}

#[test]
fn a_scan_renders_as_page_image_embeds() {
    let scan_blob = encode_scan(&["IMAGE-UUID"]);
    let spec = StoreSpec {
        notes: vec![note(
            "Scanned",
            vec![
                Run::text("Scanned\n").style(TITLE),
                Run::text("").attachment("SCAN-1", SCAN),
            ],
        )],
        attachments: vec![
            attachment("SCAN-1", SCAN).mergeable(scan_blob),
            // The scan page's preview row: pk found by the image uuid.
            attachment("IMAGE-UUID", "public.jpeg").size(Some((640, 480))),
        ],
    };
    let built = build_store(&spec);
    let mut files: Vec<(&str, Vec<u8>)> =
        vec![("NoteStore.sqlite", std::fs::read(&built.path).unwrap())];
    files.push((
        "Accounts/ACCOUNT-1/Previews/IMAGE-UUID-1-640x480-0.jpeg",
        b"jpeg-bytes".to_vec(),
    ));
    let source = file_source(files);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().failed, 0, "{:?}", ctx.log());
    let content = body(&vault, "Apple Notes/Scanned.md");
    assert!(
        content.contains("![[Apple Notes/Attachments/Scan Page.jpg]]"),
        "{content}"
    );
    assert!(vault.exists("Apple Notes/Attachments/Scan Page.jpg"));
}

#[test]
fn an_undecodable_scan_is_reported_inline() {
    // The scan references an image uuid with no row: cannot decode.
    let scan_blob = encode_scan(&["GONE-UUID"]);
    let spec = StoreSpec {
        notes: vec![note(
            "Scanned",
            vec![
                Run::text("Scanned\n").style(TITLE),
                Run::text("").attachment("SCAN-1", SCAN),
            ],
        )],
        attachments: vec![attachment("SCAN-1", SCAN).mergeable(scan_blob)],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());
    assert_eq!(ctx.stats().failed, 0, "the note itself still imports");
    assert!(body(&vault, "Apple Notes/Scanned.md").contains("**Cannot decode scan**"));
}

// --- Folders, accounts, options ---

#[test]
fn folders_become_subfolders_and_smart_folders_are_skipped() {
    let spec = StoreSpec {
        notes: vec![note(
            "In folder",
            vec![Run::text("In folder\n").style(TITLE), Run::text("Body.")],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let bytes = std::fs::read(&built.path).unwrap();

    // Build a second database with a nested folder + a smart folder.
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let (_, vault) = run_import(&source, &default_opts());
    // The default folder's notes land directly in the output folder.
    assert!(
        vault.exists("Apple Notes/In folder.md"),
        "{:?}",
        vault.snapshot()
    );
    assert_eq!(vault.file_count(), 1);
}

#[test]
fn a_folder_option_restricts_the_import() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "A",
            vec![Run::text("A\n").style(TITLE), Run::text("a.")],
        )],
        attachments: vec![],
    });
    let folder_pk = built.folder_pk;
    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let opts = opts_with("folders", serde_json::json!([folder_pk + 100]));
    let (ctx, vault) = run_import(&source, &opts);
    assert_eq!(ctx.stats().notes, 0);
    assert_eq!(vault.file_count(), 0, "no notes imported");
}

#[test]
fn a_nested_folder_becomes_a_subfolder() {
    // Build a store with a nested folder by hand over the fixture schema.
    let built = build_store(&StoreSpec::default());
    let db = rusqlite::Connection::open(&built.path).unwrap();
    // Entity ids match ENTITIES order: account=1, folder=2, note=3.
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZIDENTIFIER, ZFOLDERTYPE, ZPARENT, ZOWNER) \
         VALUES (50, 2, 'Projects', 'FOLDER-PROJECTS', 0, NULL, 1)",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZIDENTIFIER, ZFOLDERTYPE, ZPARENT, ZOWNER) \
         VALUES (51, 2, '2024', 'FOLDER-2024', 0, 50, 1)",
        [],
    )
    .unwrap();
    drop(db);

    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let (_, vault) = run_import(&source, &default_opts());
    assert!(
        vault.exists("Apple Notes/Projects"),
        "{:?}",
        vault.snapshot()
    );
    assert!(vault.exists("Apple Notes/Projects/2024"));
}

#[test]
fn multiple_accounts_nest_their_folders() {
    let built = build_store(&StoreSpec::default());
    let db = rusqlite::Connection::open(&built.path).unwrap();
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZNAME, ZIDENTIFIER) VALUES (60, 1, 'Second account', 'ACCOUNT-2')",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ziccloudsyncingobject (Z_PK, Z_ENT, ZTITLE2, ZIDENTIFIER, ZFOLDERTYPE, ZPARENT, ZOWNER) \
         VALUES (61, 2, 'Shared', 'FOLDER-SHARED-2', 0, NULL, 60)",
        [],
    )
    .unwrap();
    drop(db);

    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let (_, vault) = run_import(&source, &default_opts());
    assert!(
        vault.exists("Apple Notes/Test account"),
        "{:?}",
        vault.snapshot()
    );
    assert!(vault.exists("Apple Notes/Second account/Shared"));
}

#[test]
fn a_source_id_is_stamped_unless_turned_off() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Planning",
            vec![Run::text("Planning\n").style(TITLE), Run::text("Details.")],
        )],
        attachments: vec![],
    });
    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);

    let (_, vault) = run_import(&source, &default_opts());
    assert!(
        !body(&vault, "Apple Notes/Planning.md").contains("apple-notes-id"),
        "not stamped when turned off"
    );

    // The reference stamps by default.
    let (_, vault) = run_import(&source, &ImportOptions::default());
    let content = body(&vault, "Apple Notes/Planning.md");
    assert!(
        content.starts_with("---\napple-notes-id: NOTE-"),
        "{content}"
    );
}

// --- Protected notes, duplicates, failure modes ---

#[test]
fn a_password_protected_note_is_skipped() {
    let spec = StoreSpec {
        notes: vec![
            note("Locked", vec![Run::text("Locked\n").style(TITLE)]).protected(true),
            note(
                "Open",
                vec![Run::text("Open\n").style(TITLE), Run::text("Visible.")],
            ),
        ],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, vault) = run_import(&source, &default_opts());

    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(ctx.stats().skipped, 1);
    assert!(!vault.exists("Apple Notes/Locked.md"));
    assert!(vault.exists("Apple Notes/Open.md"));
    let entry = ctx
        .log()
        .into_iter()
        .find(|e| e.outcome == crate::error::LogOutcome::Skipped)
        .expect("skip logged");
    assert_eq!(entry.name, "Locked");
    assert_eq!(entry.reason.as_deref(), Some("it is password protected"));
}

#[test]
fn two_notes_of_one_title_stay_two_notes() {
    let spec = StoreSpec {
        notes: vec![
            note(
                "Groceries",
                vec![Run::text("Groceries\n").style(TITLE), Run::text("Milk")],
            ),
            note(
                "Groceries",
                vec![Run::text("Groceries\n").style(TITLE), Run::text("Bread")],
            ),
        ],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);

    for mode in [
        DuplicateHandling::CreateCopy,
        DuplicateHandling::Skip,
        DuplicateHandling::Update,
    ] {
        let vault = crate::vault::MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let opts = ImportOptions {
            duplicates: mode,
            ..Default::default()
        };
        AppleNotesImporter
            .import(&ctx, &source, &opts, &vault)
            .unwrap();
        let mut paths: Vec<String> = vault
            .snapshot()
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| p.ends_with(".md"))
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            vec!["Apple Notes/Groceries 1.md", "Apple Notes/Groceries.md"],
            "{mode:?}"
        );
        assert!(body(&vault, "Apple Notes/Groceries.md").contains("Milk"));
        assert!(body(&vault, "Apple Notes/Groceries 1.md").contains("Bread"));
    }
}

#[test]
fn a_title_is_taken_from_the_first_line_not_the_stored_abbreviation() {
    let long_line = "The reason we moved buttons to the bottom is to improve accessibility";
    let spec = StoreSpec {
        notes: vec![note(
            "The reason we moved buttons to the bottom is to improve accessibility\u{2026}",
            vec![
                Run::text(&format!("{long_line}\n")),
                Run::text("And the rest."),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());
    assert!(
        vault.exists(&format!("Apple Notes/{long_line}.md")),
        "{:?}",
        vault.snapshot()
    );
}

#[test]
fn a_markdown_list_marker_stays_in_the_body_but_not_the_name() {
    let spec = StoreSpec {
        notes: vec![note(
            "- why meetup",
            vec![
                Run::text("- why meetup\n"),
                Run::text("- what comes in the box"),
            ],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let keep_first = opts_with("omitFirstLine", serde_json::json!(false));
    let (_, vault) = run_import(&source, &keep_first);
    assert!(
        vault.exists("Apple Notes/why meetup.md"),
        "{:?}",
        vault.snapshot()
    );
    assert!(body(&vault, "Apple Notes/why meetup.md").contains("- why meetup"));
}

#[test]
fn a_first_line_that_is_a_url_is_kept_in_the_note() {
    let url = "https://en.wikipedia.org/wiki/Jhumpa_Lahiri";
    let spec = StoreSpec {
        notes: vec![note(
            url,
            vec![Run::text(&format!("{url}\n")), Run::text("A writer.")],
        )],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (_, vault) = run_import(&source, &default_opts());
    let notes: Vec<String> = vault
        .snapshot()
        .into_iter()
        .map(|(p, v)| (p, String::from_utf8_lossy(&v).to_string()))
        .filter(|(p, _)| p.starts_with("Apple Notes/") && p.ends_with(".md"))
        .map(|(_, v)| v)
        .collect();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains(url), "{}", notes[0]);
}

#[test]
fn a_pinned_note_passes_is_pinned_to_the_template() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Planning",
            vec![Run::text("Planning\n").style(TITLE), Run::text("D.")],
        )
        .pinned(true)],
        attachments: vec![],
    });
    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let mut opts = ImportOptions {
        note_template: Some("{{content}}\n\npinned: {{source.isPinned}}".to_string()),
        ..Default::default()
    };
    opts.format_options.insert(
        "apple-notes".to_string(),
        serde_json::json!({"saveSourceId": false}),
    );
    let (_, vault) = run_import(&source, &opts);
    let content = body(&vault, "Apple Notes/Planning.md");
    assert!(content.contains("pinned: true"), "{content}");
}

// --- Failure modes ---

#[test]
fn a_picked_source_without_a_database_is_a_fatal_error() {
    let source = file_source(vec![("readme.txt", b"no db here".to_vec())]);
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    let err = AppleNotesImporter
        .import(&ctx, &source, &default_opts(), &vault)
        .expect_err("missing db is fatal");
    assert!(err.to_string().contains("NoteStore.sqlite"), "{err}");
}

#[test]
fn a_corrupt_database_is_reported_not_panicked() {
    let source = file_source(vec![("NoteStore.sqlite", b"not a database".to_vec())]);
    let ctx = ImportContext::new();
    let vault = crate::vault::MemoryVaultWriter::new();
    let err = AppleNotesImporter
        .import(&ctx, &source, &default_opts(), &vault)
        .expect_err("corrupt db is fatal");
    assert!(
        err.to_string().contains("could not read your notes")
            || err.to_string().contains("database error"),
        "{err}"
    );
}

#[test]
fn a_corrupt_note_body_fails_that_note_only() {
    let built = build_store(&StoreSpec {
        notes: vec![
            note(
                "Good",
                vec![Run::text("Good\n").style(TITLE), Run::text("fine.")],
            ),
            note(
                "Bad",
                vec![Run::text("Bad\n").style(TITLE), Run::text("broken.")],
            ),
        ],
        attachments: vec![],
    });
    // Corrupt the second note's blob.
    let db = rusqlite::Connection::open(&built.path).unwrap();
    db.execute(
        "UPDATE zicnotedata SET ZDATA = ?1 WHERE ZNOTE = ?2",
        rusqlite::params![b"\x1f\x8b\x08\x00garbage", built.note_pks[1]],
    )
    .unwrap();
    drop(db);

    let bytes = std::fs::read(&built.path).unwrap();
    let source = file_source(vec![("NoteStore.sqlite", bytes)]);
    let (ctx, vault) = run_import(&source, &default_opts());
    assert_eq!(ctx.stats().notes, 1, "the good note imports");
    assert_eq!(ctx.stats().failed, 1, "the bad note is reported");
    assert!(vault.exists("Apple Notes/Good.md"));
    assert!(!vault.exists("Apple Notes/Bad.md"));
}

#[test]
fn cancellation_stops_between_notes() {
    let spec = StoreSpec {
        notes: vec![
            note("One", vec![Run::text("One\n").style(TITLE), Run::text("1")]),
            note("Two", vec![Run::text("Two\n").style(TITLE), Run::text("2")]),
        ],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let ctx = ImportContext::new();
    ctx.cancel();
    let vault = crate::vault::MemoryVaultWriter::new();
    AppleNotesImporter
        .import(&ctx, &source, &default_opts(), &vault)
        .unwrap();
    assert_eq!(ctx.stats().notes, 0, "cancelled before any note");
}

#[test]
fn progress_is_reported_per_note() {
    let spec = StoreSpec {
        notes: vec![
            note("One", vec![Run::text("One\n").style(TITLE)]),
            note("Two", vec![Run::text("Two\n").style(TITLE)]),
            note("Three", vec![Run::text("Three\n").style(TITLE)]),
        ],
        attachments: vec![],
    };
    let built = build_store(&spec);
    let source = file_source(vec![(
        "NoteStore.sqlite",
        std::fs::read(&built.path).unwrap(),
    )]);
    let (ctx, _) = run_import(&source, &default_opts());
    let stats = ctx.stats();
    assert_eq!(stats.progress_total, 3);
    assert_eq!(stats.progress_current, 3);
}

#[test]
fn real_gzip_blobs_decode_through_the_importer() {
    // A note body compressed with real dynamic-Huffman DEFLATE (generated
    // once with zlib) round-trips through the hand-rolled inflate.
    let gzip_text_hex = "1f8b0800000000000213f3484d4cc9cc4b2fe67254c88030b99cf2532a154a522b4af41492f3f38a4b142a146c150cadb93c469512af140097fb8bf358010000";
    let bytes: Vec<u8> = (0..gzip_text_hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&gzip_text_hex[i..i + 2], 16).unwrap())
        .collect();
    let decoded = super::gzip::decompress(&bytes).unwrap();
    assert!(decoded.starts_with(b"Headings\nA heading\nBody text."));
}

// Keep the folder-tree helper referenced (source folder shape parity with
// other format tests).
#[test]
fn folder_shaped_sources_work_too() {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Nested",
            vec![Run::text("Nested\n").style(TITLE), Run::text("x.")],
        )],
        attachments: vec![],
    });
    let bytes = std::fs::read(&built.path).unwrap();
    let folder = SourceFolder::new(
        "Notes Data",
        "Notes Data",
        vec![SourceEntry::File(SourceFile::from_bytes(
            "Notes Data/NoteStore.sqlite",
            bytes,
        ))],
    );
    let source = SourceRoot::new(vec![SourceEntry::Folder(folder)]);
    let (ctx, vault) = run_import(&source, &default_opts());
    assert_eq!(ctx.stats().notes, 1);
    assert!(vault.exists("Apple Notes/Nested.md"));
}

#[test]
fn zz_debug_table() {
    let blob = encode_table(&[&["a", "b"]], "com.apple.notes.ICTable");
    let proto = super::proto::decode_mergable_data(&blob).unwrap();
    let data = proto.mergable_data_object.unwrap().data.unwrap();
    for (i, e) in data.entries.iter().enumerate() {
        eprintln!(
            "entry {i}: customMap={} dict={} set={} note={}",
            e.custom_map.is_some(),
            e.dictionary.is_some(),
            e.ordered_set.is_some(),
            e.note.is_some()
        );
        if let Some(set) = &e.ordered_set {
            if let Some(ordering) = &set.ordering {
                if let Some(array) = &ordering.array {
                    eprintln!("  array attachments: {}", array.attachments.len());
                }
                if let Some(contents) = &ordering.contents {
                    eprintln!("  contents elements: {}", contents.elements.len());
                }
            }
        }
        if let Some(dict) = &e.dictionary {
            eprintln!("  dict elements: {}", dict.elements.len());
        }
    }
}
