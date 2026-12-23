//! Data-loss regressions for the Apple Notes importer: which database is
//! read, which source file an attachment is copied from, and when `Update`
//! may overwrite a note already in the vault.

use super::store::{attachment, build_store, note, Run, StoreSpec};
use crate::context::ImportContext;
use crate::formats::apple_notes::AppleNotesImporter;
use crate::formats::FormatImporter;
use crate::model::{SourceEntry, SourceFile, SourceRoot};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::vault::{MemoryVaultWriter, VaultWriter};

fn file_source(files: Vec<(String, Vec<u8>)>) -> SourceRoot {
    SourceRoot::new(
        files
            .into_iter()
            .map(|(path, bytes)| SourceEntry::File(SourceFile::from_bytes(&path, bytes)))
            .collect(),
    )
}

fn groceries_db() -> Vec<u8> {
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Groceries",
            vec![Run::text("Groceries\n"), Run::text("Milk")],
        )],
        ..Default::default()
    });
    std::fs::read(&built.path).unwrap()
}

fn import(
    source: &SourceRoot,
    vault: &MemoryVaultWriter,
    mode: DuplicateHandling,
) -> ImportContext {
    let ctx = ImportContext::new();
    let opts = ImportOptions {
        duplicates: mode,
        ..Default::default()
    };
    AppleNotesImporter
        .import(&ctx, source, &opts, vault)
        .expect("import succeeds");
    ctx
}

#[test]
fn the_note_store_is_preferred_over_another_database_listed_first() {
    // Listing order decided which file was read: a stray `.db` next to
    // NoteStore.sqlite was opened instead and the import failed.
    let source = file_source(vec![
        ("cache.db".to_string(), b"not the notes database".to_vec()),
        ("NoteStore.sqlite".to_string(), groceries_db()),
    ]);
    let vault = MemoryVaultWriter::new();
    let ctx = import(&source, &vault, DuplicateHandling::CreateCopy);
    assert_eq!(ctx.stats().notes, 1, "{:?}", ctx.log());
    assert!(vault.exists("Apple Notes/Groceries.md"));
}

fn update_over(vault_mtime: i64) -> String {
    let source = file_source(vec![("NoteStore.sqlite".to_string(), groceries_db())]);
    let vault = MemoryVaultWriter::new();
    vault
        .write_file(
            "Apple Notes/Groceries.md",
            b"my edits",
            FileTimes::from_millis(None, Some(vault_mtime)),
        )
        .unwrap();
    import(&source, &vault, DuplicateHandling::Update);
    String::from_utf8(vault.read_file("Apple Notes/Groceries.md").unwrap()).unwrap()
}

#[test]
fn update_keeps_a_vault_note_newer_than_the_apple_note() {
    // Far in the future: the user edited the note after importing it.
    assert_eq!(update_over(9_000_000_000_000), "my edits");
    // Older than the Apple note: the source moved on, so it is updated.
    assert!(update_over(0).contains("Milk"));
}

#[test]
fn an_attachment_is_not_copied_from_a_path_that_only_ends_with_its_name() {
    // The case-insensitive fallback matched any path ending in the
    // attachment's relative path, with no `/` boundary, so another
    // folder's file (`xMedia/...`) was copied into the note.
    let built = build_store(&StoreSpec {
        notes: vec![note(
            "Holiday",
            vec![
                Run::text("Holiday\n"),
                Run::text("Text.\n"),
                Run::text("").attachment("PHOTO-1", "public.jpeg"),
            ],
        )],
        attachments: vec![attachment("PHOTO-1", "public.jpeg")
            .media_filename(Some("photo.png".to_string()))
            .media_uti(Some("public.png".to_string()))],
    });
    let media_identifier = built.media_files[0].0.clone();
    let source = file_source(vec![
        (
            "NoteStore.sqlite".to_string(),
            std::fs::read(&built.path).unwrap(),
        ),
        (
            format!("Unrelated/xMedia/{media_identifier}/photo.png"),
            b"someone else's file".to_vec(),
        ),
    ]);
    let vault = MemoryVaultWriter::new();
    import(&source, &vault, DuplicateHandling::CreateCopy);
    for (path, bytes) in vault.snapshot() {
        assert_ne!(bytes, b"someone else's file", "copied into {path}");
    }
}

#[test]
fn notes_differing_only_in_case_get_distinct_paths() {
    // `Foo.md` and `foo.md` are one file on macOS and Windows, so the
    // second note silently replaced the first there.
    let built = build_store(&StoreSpec {
        notes: vec![
            note("Foo", vec![Run::text("Foo\n"), Run::text("upper")]),
            note("foo", vec![Run::text("foo\n"), Run::text("lower")]),
        ],
        ..Default::default()
    });
    let source = file_source(vec![(
        "NoteStore.sqlite".to_string(),
        std::fs::read(&built.path).unwrap(),
    )]);
    for mode in [DuplicateHandling::CreateCopy, DuplicateHandling::Update] {
        let vault = MemoryVaultWriter::new();
        let ctx = import(&source, &vault, mode);
        assert_eq!(ctx.stats().notes, 2, "{:?}", ctx.log());
        let names: Vec<String> = vault
            .list_dir("Apple Notes")
            .into_iter()
            .filter(|n| n.ends_with(".md"))
            .collect();
        let mut folded: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
        folded.sort();
        folded.dedup();
        assert_eq!(folded.len(), 2, "{mode:?}: {names:?}");
    }
}

#[test]
fn update_keeps_a_changed_first_line_the_old_file_name_does_not_hold() {
    // An update writes to the file the earlier import made, found by the
    // Apple id, whatever the note's first line says now.
    let source = |first: &str| {
        let built = build_store(&StoreSpec {
            notes: vec![note(
                first,
                vec![Run::text(&format!("{first}\n")), Run::text("Milk")],
            )
            .identifier(Some("NOTE-1".to_string()))],
            ..Default::default()
        });
        file_source(vec![(
            "NoteStore.sqlite".to_string(),
            std::fs::read(&built.path).unwrap(),
        )])
    };
    // A numbered name still holds the first line.
    for (path, first, kept) in [
        ("Apple Notes/Groceries.md", "Groceries for Sunday", true),
        ("Apple Notes/Groceries 1.md", "Groceries", false),
    ] {
        let vault = MemoryVaultWriter::new();
        import(&source("Groceries"), &vault, DuplicateHandling::Update);
        let imported = vault.read_file("Apple Notes/Groceries.md").unwrap();
        let vault = MemoryVaultWriter::new();
        // Older than the Apple note, so that it is updated.
        let old = [imported.as_slice(), b"\nold"].concat();
        vault
            .write_file(path, &old, FileTimes::from_millis(None, Some(0)))
            .unwrap();
        import(&source(first), &vault, DuplicateHandling::Update);
        let body = String::from_utf8(vault.read_file(path).unwrap()).unwrap();
        assert!(body.contains("Milk") && !body.contains("old"), "{body}");
        assert_eq!(body.contains(first), kept, "{body}");
    }
}
