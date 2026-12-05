//! Tests for the TextBundle / TextPack importer (port of textbundle convert.test.ts plus import-flow coverage).
//! (Split from the implementation file to keep both sides readable.)

use super::*;
use crate::vault::MemoryVaultWriter;
use std::path::PathBuf;

fn fixture_path(rel: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/textbundle")
        .join(rel)
}

fn folder_entry(rel: &str) -> SourceEntry {
    SourceEntry::Folder(SourceFolder::from_disk(fixture_path(rel)).expect("fixture folder"))
}

fn file_entry(rel: &str) -> SourceEntry {
    SourceEntry::File(SourceFile::on_disk(fixture_path(rel)).expect("fixture file"))
}

fn zip_entry(name: &str, bytes: Vec<u8>) -> SourceEntry {
    SourceEntry::File(SourceFile::from_bytes(name, bytes))
}

fn run_import(source: SourceRoot) -> (ImportContext, MemoryVaultWriter) {
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    TextbundleImporter
        .import(&ctx, &source, &ImportOptions::default(), &vault)
        .expect("import should not fail fatally");
    (ctx, vault)
}

fn read_note(vault: &MemoryVaultWriter, name: &str) -> String {
    String::from_utf8(
        vault
            .read_file(&format!("Textbundle/{name}.md"))
            .expect(name),
    )
    .unwrap()
}

fn expected(rel: &str) -> String {
    std::fs::read_to_string(fixture_path(rel)).expect(rel)
}

// ------------------------------------------------------------------
// Conversion helpers (port of convert.test.ts)
// ------------------------------------------------------------------

#[test]
fn detects_markdown_bundles() {
    assert_eq!(
        is_markdown_bundle("{\"type\":\"public.plain-text\"}"),
        Some(false)
    );
    assert_eq!(
        is_markdown_bundle("{\"type\":\"net.daringfireball.markdown\"}"),
        Some(true)
    );
    // The type is optional, and a bundle without one is taken as markdown.
    assert_eq!(is_markdown_bundle("{\"version\":2}"), Some(true));
    assert_eq!(is_markdown_bundle("not json"), None);
}

#[test]
fn strips_the_bundle_suffix_for_note_names() {
    assert_eq!(bundle_note_name("Example.textbundle"), "Example");
    assert_eq!(bundle_note_name("Example"), "Example");
    assert_eq!(bundle_note_name("example.textpack"), "example.textpack");
}

#[test]
fn rewrites_asset_embeds_and_leaves_other_links_alone() {
    assert_eq!(
        convert_textbundle_note("![](https://example.com/a.png)", "Textbundle/assets"),
        "![](https://example.com/a.png)"
    );
    assert_eq!(
        convert_textbundle_note("before ![](assets/pic.png) after", "Textbundle/assets"),
        "before ![[Textbundle/assets/pic.png]] after"
    );
    // An empty or root folder contributes no prefix.
    assert_eq!(
        convert_textbundle_note("![](assets/pic.png)", ""),
        "![[pic.png]]"
    );
    assert_eq!(
        convert_textbundle_note("![](assets/pic.png)", "/"),
        "![[pic.png]]"
    );
    assert_eq!(
        convert_textbundle_note("![](assets/sub/deep.png)", "A/assets"),
        "![[A/assets/sub/deep.png]]"
    );
}

#[test]
fn unterminated_asset_links_are_left_in_place() {
    assert_eq!(
        convert_textbundle_note("look ![](assets/oops", "A/assets"),
        "look ![](assets/oops"
    );
}

// ------------------------------------------------------------------
// The three source shapes against the recorded fixtures
// ------------------------------------------------------------------

#[test]
fn there_are_bundles_to_convert() {
    assert!(fixture_path("Textbundle Example v1.textbundle").is_dir());
}

#[test]
fn converts_a_picked_textbundle_folder_v1() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![folder_entry(
        "Textbundle Example v1.textbundle",
    )]));
    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(ctx.stats().attachments, 1);
    assert_eq!(
        read_note(&vault, "Textbundle Example v1"),
        expected("expected/Textbundle Example v1/Textbundle Example v1.md")
    );
    let asset = vault
        .read_file("Textbundle/assets/textbundle.png")
        .expect("asset");
    assert_eq!(
        asset,
        std::fs::read(fixture_path(
            "Textbundle Example v1.textbundle/assets/textbundle.png"
        ))
        .unwrap()
    );
}

#[test]
fn converts_a_picked_textbundle_folder_v2() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![folder_entry(
        "Textbundle Example v2.textbundle",
    )]));
    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(
        read_note(&vault, "Textbundle Example v2"),
        expected("expected/Textbundle Example v2/Textbundle Example v2.md")
    );
}

#[test]
fn converts_a_textpack() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![file_entry("example.textpack")]));
    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(
        read_note(&vault, "Textbundle Example"),
        expected("expected/example/Textbundle Example.md")
    );
}

#[test]
fn converts_a_second_textpack() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![file_entry("example 2.textpack")]));
    assert_eq!(ctx.stats().notes, 1);
    assert_eq!(
        read_note(&vault, "Textpack Example"),
        expected("expected/example 2/Textpack Example.md")
    );
}

#[test]
fn converts_a_zip_of_bundles() {
    let (ctx, vault) = run_import(SourceRoot::new(vec![file_entry("Ulysses Export.zip")]));
    assert_eq!(ctx.stats().notes, 2, "two bundles in the archive");

    let notes: Vec<String> = vault
        .snapshot()
        .into_iter()
        .filter(|(path, _)| path.ends_with(".md"))
        .map(|(_, bytes)| String::from_utf8(bytes).unwrap())
        .collect();
    // The recorded fixture's file name went through a different zip
    // name decoder (cp437 mojibake); the note content is the contract,
    // matched as a set against both recorded notes.
    let mut expected_notes: Vec<String> =
        std::fs::read_dir(fixture_path("expected/Ulysses Export"))
            .expect("expected dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("md"))
            .map(|p| std::fs::read_to_string(p).expect("expected note"))
            .collect();
    expected_notes.sort();
    let mut produced = notes;
    produced.sort();
    assert_eq!(
        produced, expected_notes,
        "both bundle notes should match their recordings"
    );
}

#[test]
fn skips_a_bundle_whose_markdown_is_something_else() {
    let zip_bytes = crate::zipio::write_zip(&[
        (
            "Plain.textbundle/info.json".to_string(),
            b"{\"type\":\"public.plain-text\"}".to_vec(),
        ),
        (
            "Plain.textbundle/text.md".to_string(),
            b"plain text".to_vec(),
        ),
    ])
    .expect("zip");
    let (ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    assert_eq!(ctx.stats().skipped, 1);
    assert_eq!(ctx.stats().notes, 0);
    assert_eq!(vault.file_count(), 0);
}

#[test]
fn group_skips_macos_noise_entries() {
    let zip_bytes = crate::zipio::write_zip(&[
        ("A.textbundle/info.json".to_string(), b"{}".to_vec()),
        ("A.textbundle/text.md".to_string(), b"# A".to_vec()),
        ("__MACOSX/._A.textbundle".to_string(), b"junk".to_vec()),
        (
            "__MACOSX/A.textbundle/._text.md".to_string(),
            b"junk".to_vec(),
        ),
        ("._top.txt".to_string(), b"junk".to_vec()),
        ("B.textbundle/._text.md".to_string(), b"junk".to_vec()),
        ("B.textbundle/info.json".to_string(), b"{}".to_vec()),
        ("B.textbundle/text.md".to_string(), b"# B".to_vec()),
    ])
    .expect("zip");

    let source = ZipSource::open(zip_bytes.clone()).expect("zip");
    let folder = source.to_source_folder("Export.zip").expect("folder");
    let files = folder.files();
    let bundles = group_files_by_textbundle("Export.zip", &files);
    assert_eq!(
        bundles.len(),
        2,
        "A and B only; the noise entries are dropped"
    );
    for (name, entries) in &bundles {
        assert!(
            !entries.iter().any(|e| e.name.starts_with("._")),
            "{name} holds junk"
        );
    }
    let names: Vec<&str> = bundles.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, vec!["A.textbundle", "B.textbundle"]);

    let (_ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    assert!(vault.exists("Textbundle/A.md"));
    assert!(vault.exists("Textbundle/B.md"));
    assert_eq!(
        vault.file_count(),
        2,
        "no `._` or `__MACOSX` bytes are written"
    );
}
