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

#[test]
fn many_unterminated_asset_links_convert_in_linear_time() {
    let body = "![](assets/".repeat(50_000);
    let started = std::time::Instant::now();
    let out = convert_textbundle_note(&body, "Textbundle/assets");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(out, body);

    // One closer, on a later line, ends none of them.
    let body = format!("{body}\n)");
    let started = std::time::Instant::now();
    let out = convert_textbundle_note(&body, "Textbundle/assets");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(out, body);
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

// ------------------------------------------------------------------
// Hostile and colliding input
// ------------------------------------------------------------------

#[test]
fn same_named_assets_of_two_bundles_link_to_their_own_bytes() {
    let zip_bytes = crate::zipio::write_zip(&[
        (
            "A.textbundle/text.md".to_string(),
            b"![](assets/img.png)".to_vec(),
        ),
        ("A.textbundle/assets/img.png".to_string(), b"AAAA".to_vec()),
        (
            "B.textbundle/text.md".to_string(),
            b"![](assets/img.png)".to_vec(),
        ),
        ("B.textbundle/assets/img.png".to_string(), b"BBBB".to_vec()),
    ])
    .expect("zip");
    let (_ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    for (note, bytes) in [("A", b"AAAA"), ("B", b"BBBB")] {
        let body = read_note(&vault, note);
        let target = body
            .strip_prefix("![[")
            .and_then(|rest| rest.split("]]").next())
            .unwrap_or_else(|| panic!("{note}: {body}"));
        assert_eq!(
            vault.read_file(target).ok().as_deref(),
            Some(&bytes[..]),
            "{note} links to {target}"
        );
    }
}

#[test]
fn asset_links_with_a_text_follow_their_own_bundles_asset() {
    let text = b"![alt](assets/i.png) [open](<assets/i.png>) ![](assets/my%20pic.png) \
                 [far](https://e.com/assets/i.png)";
    let zip_bytes = crate::zipio::write_zip(&[
        ("A.textbundle/text.md".to_string(), text.to_vec()),
        ("A.textbundle/assets/i.png".to_string(), b"AAAA".to_vec()),
        (
            "A.textbundle/assets/my pic.png".to_string(),
            b"PIC".to_vec(),
        ),
        ("B.textbundle/text.md".to_string(), text.to_vec()),
        ("B.textbundle/assets/i.png".to_string(), b"BBBB".to_vec()),
        // A name holding a literal escape is matched as written.
        (
            "B.textbundle/assets/my%20pic.png".to_string(),
            b"RAW".to_vec(),
        ),
    ])
    .expect("zip");
    let (_ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    let read = |path: &str| vault.read_file(path).expect(path);
    assert_eq!(
        read_note(&vault, "A"),
        "![alt](assets/i.png) [open](<assets/i.png>) ![[Textbundle/assets/my pic.png]] \
         [far](https://e.com/assets/i.png)"
    );
    assert_eq!(read("Textbundle/assets/i.png"), b"AAAA");
    assert_eq!(read("Textbundle/assets/my pic.png"), b"PIC");
    assert_eq!(
        read_note(&vault, "B"),
        "![alt](<Textbundle/assets/i 1.png>) [open](<Textbundle/assets/i 1.png>) \
         ![[Textbundle/assets/my%20pic.png]] [far](https://e.com/assets/i.png)"
    );
    assert_eq!(read("Textbundle/assets/i 1.png"), b"BBBB");
    assert_eq!(read("Textbundle/assets/my%20pic.png"), b"RAW");
}

#[test]
fn an_archive_that_is_one_bundle_is_imported() {
    let bundle = |root: &str| {
        let file = |name: &str, bytes: &[u8]| (format!("{root}{name}"), bytes.to_vec());
        crate::zipio::write_zip(&[
            file("info.json", b"{}"),
            file("text.md", b"![](assets/i.png)"),
            file("assets/i.png", b"I"),
            (format!("__MACOSX/{root}._text.md"), b"junk".to_vec()),
            file("._info.json", b"junk"),
        ])
        .expect("zip")
    };
    for (archive, root, note) in [
        ("Foo.zip", "", "Foo"),
        ("Foo.zip", "Bar/", "Bar"),
        ("Foo.textpack", "", "Foo"),
    ] {
        let (ctx, vault) = run_import(SourceRoot::new(vec![zip_entry(archive, bundle(root))]));
        assert_eq!(ctx.stats().notes, 1, "{archive} {root}");
        assert_eq!(ctx.stats().failed, 0, "{archive} {root}");
        assert_eq!(
            read_note(&vault, note),
            "![[Textbundle/assets/i.png]]",
            "{archive} {root}"
        );
        assert_eq!(vault.file_count(), 2, "{archive} {root}");
    }
}

#[test]
fn an_archive_without_a_bundle_is_reported() {
    let zip_bytes = crate::zipio::write_zip(&[
        ("a/text.md".to_string(), b"a".to_vec()),
        ("b/notes.md".to_string(), b"b".to_vec()),
    ])
    .expect("zip");
    let (ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    assert_eq!(vault.file_count(), 0);
    assert_eq!(ctx.stats().failed, 1);
}

#[test]
fn traversal_bundle_and_asset_names_stay_in_the_output_folder() {
    let zip_bytes = crate::zipio::write_zip(&[
        ("../../evil.textbundle/text.md".to_string(), b"x".to_vec()),
        (
            "ok.textbundle/assets/../../../../pwn.png".to_string(),
            b"p".to_vec(),
        ),
        (
            "ok.textbundle/text.md".to_string(),
            b"![](assets/../../pwn.png)".to_vec(),
        ),
    ])
    .expect("zip");
    let (_ctx, vault) = run_import(SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]));
    for (path, _) in vault.snapshot() {
        assert!(path.starts_with("Textbundle/"), "{path}");
        assert!(!path.split('/').any(|seg| seg == ".."), "{path}");
    }
}

#[test]
fn grouping_many_bundles_is_not_quadratic() {
    let files: Vec<(String, Vec<u8>)> = (0..30_000)
        .map(|i| (format!("B{i}.textbundle/text.md"), b"x".to_vec()))
        .collect();
    let zip_bytes = crate::zipio::write_zip(&files).expect("zip");
    let source = ZipSource::open(zip_bytes).expect("zip");
    let folder = source.to_source_folder("Export.zip").expect("folder");
    let files = folder.files();
    let started = std::time::Instant::now();
    let bundles = group_files_by_textbundle("Export.zip", &files);
    assert_eq!(bundles.len(), 30_000);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn multibyte_bundle_names_do_not_panic() {
    assert_eq!(bundle_note_name("日本語.textbundle"), "日本語");
    // `/.textbundle$/` takes one character before the suffix, here `😀`.
    assert_eq!(bundle_note_name("😀textbundle"), "");
    assert_eq!(
        convert_textbundle_note("😀![](assets/日本.png)😀![](assets/", "F/assets"),
        "😀![[F/assets/日本.png]]😀![](assets/"
    );
}

/// A vault that refuses one asset, standing in for a full disk or a
/// permission error on a single file.
struct RefusesBadAsset(MemoryVaultWriter);

impl VaultWriter for RefusesBadAsset {
    fn exists(&self, path: &str) -> bool {
        self.0.exists(path)
    }
    fn is_folder(&self, path: &str) -> bool {
        self.0.is_folder(path)
    }
    fn create_folder(&self, path: &str) -> crate::error::Result<()> {
        self.0.create_folder(path)
    }
    fn write_file(
        &self,
        path: &str,
        bytes: &[u8],
        times: crate::time::FileTimes,
    ) -> crate::error::Result<()> {
        if path.ends_with("bad.png") {
            return Err(crate::error::ImportError::other("disk full"));
        }
        self.0.write_file(path, bytes, times)
    }
    fn read_file(&self, path: &str) -> crate::error::Result<Vec<u8>> {
        self.0.read_file(path)
    }
    fn remove_file(&self, path: &str) -> crate::error::Result<()> {
        self.0.remove_file(path)
    }
    fn list_dir(&self, path: &str) -> Vec<String> {
        self.0.list_dir(path)
    }
}

#[test]
fn one_asset_failing_to_write_does_not_lose_the_bundles_note() {
    let zip_bytes = crate::zipio::write_zip(&[
        ("A.textbundle/text.md".to_string(), b"kept text".to_vec()),
        ("A.textbundle/assets/bad.png".to_string(), b"BAD".to_vec()),
        ("A.textbundle/assets/good.png".to_string(), b"OK".to_vec()),
    ])
    .expect("zip");
    let ctx = ImportContext::new();
    let vault = RefusesBadAsset(MemoryVaultWriter::new());
    TextbundleImporter
        .import(
            &ctx,
            &SourceRoot::new(vec![zip_entry("Export.zip", zip_bytes)]),
            &ImportOptions::default(),
            &vault,
        )
        .expect("import should not fail fatally");
    assert_eq!(read_note(&vault.0, "A"), "kept text");
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.outcome == crate::error::LogOutcome::Failed
                && entry.name == "bad.png"),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn an_angled_asset_link_with_a_title_does_not_swallow_the_next_one() {
    let note = "![](<assets/a.png> \"t\") text ![](<assets/b c.png>)";
    assert_eq!(
        convert_textbundle_note(note, "T/assets"),
        "![](<assets/a.png> \"t\") text ![[T/assets/b c.png]]"
    );
}
