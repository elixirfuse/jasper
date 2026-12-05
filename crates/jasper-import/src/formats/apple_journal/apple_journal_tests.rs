//! Tests for the Apple Journal importer: the fixture-driven conversion
//! cases ported from the reference suite's `convert.test.ts`, plus the
//! import-flow wiring (folder, index skip, options, cancellation).

use super::convert::convert_journal_entry;
use super::AppleJournalImporter;
use crate::context::ImportContext;
use crate::formats::FormatImporter;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::ImportOptions;
use crate::vault::{MemoryVaultWriter, VaultWriter};

const COMPLEX_HTML: &str =
    include_str!("../../../tests/fixtures/journal/entry-complex-metadata.html");
const COMPLEX_EXPECTED: &str =
    include_str!("../../../tests/fixtures/journal/expected/entry-complex-metadata.md");
const ASSETS_HTML: &str = include_str!("../../../tests/fixtures/journal/entry-with-assets.html");
const ASSETS_EXPECTED: &str =
    include_str!("../../../tests/fixtures/journal/expected/entry-with-assets.md");

/// The staged fixtures, mirroring the reference suite's `fixtures()` scan
/// over `tests/journal` (`<name>.html` -> `expected/<name>.md`).
const ENTRY_FIXTURES: [(&str, &str, &str); 2] = [
    (
        "entry-complex-metadata.html",
        COMPLEX_HTML,
        COMPLEX_EXPECTED,
    ),
    ("entry-with-assets.html", ASSETS_HTML, ASSETS_EXPECTED),
];

fn fixture_source() -> SourceRoot {
    SourceRoot::new(
        ENTRY_FIXTURES
            .iter()
            .map(|(name, html, _)| {
                SourceEntry::File(SourceFile::from_bytes(*name, html.as_bytes().to_vec()))
            })
            .collect(),
    )
}

fn run_import(source: &SourceRoot, opts: &ImportOptions) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    AppleJournalImporter
        .import(&ctx, source, opts, &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

// -- ported from convert.test.ts -------------------------------------------

#[test]
fn there_are_entries_to_convert() {
    assert!(
        !ENTRY_FIXTURES.is_empty(),
        "expected at least one staged .html fixture"
    );
    for (name, html, _) in ENTRY_FIXTURES {
        assert!(!html.trim().is_empty(), "fixture {name} is empty");
    }
}

#[test]
fn converts_each_entry() {
    for (name, html, expected) in ENTRY_FIXTURES {
        let markdown = convert_journal_entry(html, true);
        assert_eq!(markdown, expected, "conversion of {name} diverged");
    }
}

#[test]
fn leaves_the_frontmatter_out_when_the_setting_is_off() {
    let markdown = convert_journal_entry(ASSETS_HTML, false);
    // The date comes from the page header rather than the asset grid, so it
    // stays either way.
    assert!(markdown.starts_with("---\ndate: "));
    assert!(!markdown.contains("state-of-mind"));
}

// -- import flow ------------------------------------------------------------

#[test]
fn imports_entries_into_the_journal_folder() {
    let (ctx, vault) = run_import(&fixture_source(), &ImportOptions::default());
    for (name, _, expected) in ENTRY_FIXTURES {
        let path = format!("Journal/{}.md", name.trim_end_matches(".html"));
        assert_eq!(
            vault.read_file(&path).unwrap(),
            expected.as_bytes(),
            "note {path} content diverged"
        );
    }
    let stats = ctx.stats();
    assert_eq!(stats.notes, 2);
    assert_eq!(stats.skipped, 0);
    assert_eq!(stats.failed, 0);
    assert_eq!(stats.progress_total, 2);
    assert_eq!(stats.progress_current, 2);
}

#[test]
fn skips_the_index_page() {
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes(
            "index.html",
            b"<html></html>".to_vec(),
        )),
        SourceEntry::File(SourceFile::from_bytes(
            "entry-with-assets.html",
            ASSETS_HTML.as_bytes().to_vec(),
        )),
    ]);
    let (ctx, vault) = run_import(&source, &ImportOptions::default());
    assert!(!vault.exists("Journal/index.md"));
    assert!(vault.exists("Journal/entry-with-assets.md"));
    let stats = ctx.stats();
    assert_eq!(stats.notes, 1);
    assert_eq!(stats.skipped, 1);
    assert!(ctx
        .log()
        .iter()
        .any(|entry| { entry.reason.as_deref() == Some("index file is not a journal entry") }));
}

#[test]
fn files_that_are_not_entry_pages_are_not_entries() {
    let source = SourceRoot::new(vec![
        SourceEntry::File(SourceFile::from_bytes("notes.txt", b"hi".to_vec())),
        SourceEntry::File(SourceFile::from_bytes(
            "entry-complex-metadata.html",
            COMPLEX_HTML.as_bytes().to_vec(),
        )),
    ]);
    let (ctx, vault) = run_import(&source, &ImportOptions::default());
    assert!(vault.exists("Journal/entry-complex-metadata.md"));
    assert_eq!(vault.file_count(), 1);
    assert_eq!(ctx.stats().notes, 1);
}

#[test]
fn stops_when_cancelled() {
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    ctx.cancel();
    AppleJournalImporter
        .import(&ctx, &fixture_source(), &ImportOptions::default(), &vault)
        .unwrap();
    assert_eq!(vault.file_count(), 0);
    assert_eq!(ctx.stats().notes, 0);
}

#[test]
fn frontmatter_toggle_flows_through_format_options() {
    let mut format_options = serde_json::Map::new();
    format_options.insert(
        "apple-journal".to_string(),
        serde_json::json!({ "frontMatterEnabled": false }),
    );
    let opts = ImportOptions {
        format_options,
        ..Default::default()
    };
    let (_, vault) = run_import(&fixture_source(), &opts);
    let note = String::from_utf8(vault.read_file("Journal/entry-with-assets.md").unwrap()).unwrap();
    assert!(note.starts_with("---\ndate: "));
    assert!(!note.contains("state-of-mind"));
}

#[test]
fn importer_identity_matches_the_reference() {
    let importer = AppleJournalImporter;
    assert_eq!(importer.extensions(), &["htm", "html"]);
    assert_eq!(importer.default_output_folder(), "Journal");
}

#[test]
fn a_page_with_no_entry_content_writes_an_empty_note() {
    let markdown = convert_journal_entry(
        "<html><body><p class=\"p1\">nothing here</p></body></html>",
        true,
    );
    assert_eq!(markdown, "");
}

// -- conversion details ------------------------------------------------------

#[test]
fn asset_types_normalize_to_frontmatter_keys() {
    let html = "<div class=\"assetGrid\">\
        <div class=\"gridItem assetType_genericMap\"><div class=\"gridItemOverlayFooter\">Place</div></div>\
        <div class=\"gridItem assetType_multiPinMap\"><div class=\"gridItemOverlayFooter\">Second</div></div>\
        <div class=\"gridItem assetType_stateOfMind\"><div class=\"gridItemOverlayText\">Calm</div></div>\
        <div class=\"gridItem assetType_livePhoto\"><div class=\"gridItemOverlayText\">ignored</div></div>\
        <div class=\"gridItem assetType_video\"><div class=\"gridItemOverlayText\">ignored</div></div>\
        <div class=\"gridItem assetType_photo\"><div class=\"gridItemOverlayText\">ignored</div></div>\
        <div class=\"gridItem\"><div class=\"gridItemOverlayText\">untyped</div></div>\
    </div>";
    let markdown = convert_journal_entry(html, true);
    assert!(markdown.contains("location:\n  - Place\n  - Second"));
    assert!(markdown.contains("state-of-mind:\n  - Calm"));
    // Files the import does not bring across are not named anywhere.
    assert!(!markdown.contains("ignored"));
    assert!(!markdown.contains("untyped"));
    assert!(!markdown.contains("photo:"));
    assert!(!markdown.contains("video:"));
    assert!(!markdown.contains("live-photo"));
}

#[test]
fn overlay_text_splits_on_commas_and_dedupes() {
    let html = "<div class=\"assetGrid\">\
        <div class=\"gridItem assetType_stateOfMind\">\
            <div class=\"gridItemOverlayText gridItemOverlayHeader\">Sad, Overwhelmed</div>\
            <div class=\"gridItemOverlayText gridItemOverlayFooter\">Health</div>\
        </div>\
    </div>";
    let markdown = convert_journal_entry(html, true);
    assert!(markdown.contains("state-of-mind:\n  - Sad\n  - Overwhelmed\n  - Health"));
}

#[test]
fn labels_and_attributes_become_tokens() {
    let html = "<div class=\"assetGrid\">\
        <div class=\"gridItem assetType_contact\">\
            <img src=\"../Resources/CONTACT1.png\" alt=\"Mom, Dad\">\
            <div class=\"gridItemOverlayText gridItemOverlayHeader\">Mom</div>\
        </div>\
    </div>";
    let markdown = convert_journal_entry(html, true);
    assert!(markdown.contains("contact:\n  - Mom\n  - Dad"));
}

#[test]
fn assets_stay_out_of_the_note_body() {
    let markdown = convert_journal_entry(ASSETS_HTML, true);
    assert!(!markdown.contains("../Resources"));
    assert!(!markdown.contains("!["));
    // The body keeps only the .p2/.p3 paragraphs and the reflection prompt.
    assert_eq!(
        markdown.lines().last(),
        Some("Paragraph two."),
        "the last body line should be the final paragraph"
    );
}

#[test]
fn entry_dates_parse_from_the_page_header() {
    use super::convert::parse_journal_date;
    assert_eq!(
        parse_journal_date("Sunday, 17 December 2023"),
        Some("2023-12-17".to_string())
    );
    assert_eq!(
        parse_journal_date("Sunday, 3 November 2024"),
        Some("2024-11-03".to_string())
    );
    // moment's non-strict parse tolerates a missing weekday.
    assert_eq!(
        parse_journal_date("17 December 2023"),
        Some("2023-12-17".to_string())
    );
    // A day past the month's length is an invalid date.
    assert_eq!(parse_journal_date("Friday, 30 February 2024"), None);
    assert_eq!(parse_journal_date("Saturday, 29 February 2023"), None);
    assert_eq!(parse_journal_date(""), None);
    assert_eq!(parse_journal_date("no date here"), None);
}
