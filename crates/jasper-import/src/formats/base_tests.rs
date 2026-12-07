//! Regression tests for same-run name collisions in [`ImporterBase`].

use super::*;
use crate::vault::MemoryVaultWriter;

fn make_base(duplicates: DuplicateHandling) -> ImporterBase {
    let opts = ImportOptions {
        duplicates,
        ..Default::default()
    };
    ImporterBase::new(FormatId::Csv, &opts)
}

#[test]
fn update_mode_never_overwrites_a_note_written_earlier_in_the_same_run() {
    // Two different source notes titled "Same" in one import: `Update`
    // replaces notes from a previous import, not this run's own output.
    let base = make_base(DuplicateHandling::Update);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let first = base
        .write_note(&ctx, &vault, "", "Same", "first", NoteWrite::default())
        .unwrap();
    let second = base
        .write_note(&ctx, &vault, "", "Same", "second", NoteWrite::default())
        .unwrap();
    assert_ne!(first.path(), second.path());
    assert_eq!(vault.read_file(first.path()).unwrap(), b"first");
    assert_eq!(vault.read_file(second.path()).unwrap(), b"second");
}

#[test]
fn update_mode_still_overwrites_a_note_from_a_previous_import() {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("N.md", b"old", FileTimes::default())
        .unwrap();
    let base = make_base(DuplicateHandling::Update);
    let ctx = ImportContext::new();
    let out = base
        .write_note(&ctx, &vault, "", "N", "new", NoteWrite::default())
        .unwrap();
    assert_eq!(
        out,
        NoteOutcome::Updated {
            path: "N.md".into()
        }
    );
    assert_eq!(vault.read_file("N.md").unwrap(), b"new");
}

#[test]
fn update_mode_never_overwrites_an_attachment_written_earlier_in_the_same_run() {
    // Two notes each embedding a different "image.png": the second must
    // not replace the first note's image.
    let base = make_base(DuplicateHandling::Update);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let first = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[1], FileTimes::default())
        .unwrap()
        .unwrap();
    let second = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[2], FileTimes::default())
        .unwrap()
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(vault.read_file(&first).unwrap(), vec![1]);
    assert_eq!(vault.read_file(&second).unwrap(), vec![2]);

    // Identical bytes are shared, not copied.
    let again = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[1], FileTimes::default())
        .unwrap()
        .unwrap();
    assert_eq!(again, first);
}

#[test]
fn skip_mode_keeps_attachments_written_earlier_in_the_same_run() {
    // `Skip` leaves pre-existing vault files alone; it must not drop the
    // second note's own (different) attachment just because this run
    // already wrote one with the same name.
    let base = make_base(DuplicateHandling::Skip);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let first = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[1], FileTimes::default())
        .unwrap()
        .unwrap();
    let second = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[2], FileTimes::default())
        .unwrap();
    let second = second.expect("same-run attachment is placed, not skipped");
    assert_ne!(first, second);
    assert_eq!(vault.read_file(&second).unwrap(), vec![2]);

    // A different file that predates the run is left alone, and the
    // note's own attachment lands beside it (see the pre-existing tests).
    vault
        .write_file("M/old.png", &[9], FileTimes::default())
        .unwrap();
    let old = base
        .write_attachment(&ctx, &vault, "M", "old.png", &[3], FileTimes::default())
        .unwrap()
        .expect("placed beside the unrelated file");
    assert_ne!(old, "M/old.png");
    assert_eq!(vault.read_file("M/old.png").unwrap(), vec![9]);
    assert_eq!(vault.read_file(&old).unwrap(), vec![3]);
}

#[test]
fn unique_path_never_falls_back_to_a_taken_name() {
    // Regression: after suffixes 1..99_999 were all taken the search gave up
    // and returned `Same.md` itself, so the next write overwrote that note.
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("Same.md", b"keep", FileTimes::default())
        .unwrap();
    for n in 1..100_000u32 {
        vault
            .write_file(&format!("Same {n}.md"), b"", FileTimes::default())
            .unwrap();
    }
    let base = make_base(DuplicateHandling::CreateCopy);
    let path = base.unique_path(&vault, "", "Same.md");
    assert!(!vault.exists(&path), "{path} is already taken");
    assert_eq!(path, "Same 100000.md");
}

/// Every duplicate mode: an attachment whose name matches a file that was
/// in the vault before the run must never overwrite it (unrelated bytes go
/// to a free sibling) and must never be dropped or linked to the unrelated
/// file. Identical bytes are reused.
#[test]
fn attachments_never_overwrite_or_link_to_an_unrelated_pre_existing_file() {
    for mode in [
        DuplicateHandling::Update,
        DuplicateHandling::Skip,
        DuplicateHandling::CreateCopy,
    ] {
        let vault = MemoryVaultWriter::new();
        vault
            .write_file("M/image.png", &[9], FileTimes::default())
            .unwrap();
        vault
            .write_file("M/same.png", &[5], FileTimes::default())
            .unwrap();
        let base = make_base(mode);
        let ctx = ImportContext::new();

        let placed = base
            .write_attachment(&ctx, &vault, "M", "image.png", &[1], FileTimes::default())
            .unwrap()
            .unwrap_or_else(|| panic!("{mode:?}: attachment dropped"));
        assert_ne!(placed, "M/image.png", "{mode:?}");
        assert_eq!(vault.read_file("M/image.png").unwrap(), vec![9], "{mode:?}");
        assert_eq!(vault.read_file(&placed).unwrap(), vec![1], "{mode:?}");

        let same = base
            .write_attachment(&ctx, &vault, "M", "same.png", &[5], FileTimes::default())
            .unwrap();
        assert_eq!(same.as_deref(), Some("M/same.png"), "{mode:?}");
    }
}

/// macOS and Windows vaults are case-insensitive: `Image.png` and
/// `image.png` in one run are the same file there.
#[test]
fn claims_are_case_insensitive() {
    let base = make_base(DuplicateHandling::Update);
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let first = base
        .write_attachment(&ctx, &vault, "M", "Image.png", &[1], FileTimes::default())
        .unwrap()
        .unwrap();
    let second = base
        .write_attachment(&ctx, &vault, "M", "image.png", &[2], FileTimes::default())
        .unwrap()
        .unwrap();
    assert_ne!(first.to_lowercase(), second.to_lowercase());

    let a = base
        .write_note(&ctx, &vault, "", "Note", "a", NoteWrite::default())
        .unwrap();
    let b = base
        .write_note(&ctx, &vault, "", "note", "b", NoteWrite::default())
        .unwrap();
    assert_ne!(a.path().to_lowercase(), b.path().to_lowercase());
}

fn at(modified_ms: i64) -> FileTimes {
    FileTimes {
        modified_ms: Some(modified_ms),
        created_ms: None,
    }
}

fn update_over(vault_mtime: i64, source_mtime: i64) -> (NoteOutcome, Vec<u8>) {
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("N.md", b"edited", at(vault_mtime))
        .unwrap();
    let base = make_base(DuplicateHandling::Update);
    let ctx = ImportContext::new();
    let out = base
        .write_note(
            &ctx,
            &vault,
            "",
            "N",
            "imported",
            NoteWrite {
                source_id: None,
                times: at(source_mtime),
                template_variables: None,
            },
        )
        .unwrap();
    (out, vault.read_file("N.md").unwrap())
}

/// An import writes the source's time onto the note, so a vault note newer
/// than its source was edited by the user and must be kept.
#[test]
fn update_mode_preserves_a_note_edited_since_the_last_import() {
    let (out, bytes) = update_over(2_000, 1_000);
    assert!(!out.written(), "{out:?}");
    assert_eq!(bytes, b"edited");

    // Same time: untouched since import, nothing to do.
    let (out, bytes) = update_over(1_000, 1_000);
    assert!(!out.written(), "{out:?}");
    assert_eq!(bytes, b"edited");

    // The source moved on and the vault note did not: update it.
    let (out, bytes) = update_over(1_000, 2_000);
    assert!(matches!(out, NoteOutcome::Updated { .. }), "{out:?}");
    assert_eq!(bytes, b"imported");
}
