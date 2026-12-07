//! `Update` matching by source id: a note renamed in the source updates its
//! earlier import in place instead of being imported again as a new file.

use super::*;
use crate::vault::MemoryVaultWriter;

const ID: &str = "x-id";

fn base(duplicates: DuplicateHandling) -> ImporterBase {
    let opts = ImportOptions {
        duplicates,
        ..Default::default()
    };
    ImporterBase::new(FormatId::Csv, &opts).with_source_ids(ID, true)
}

fn with_id(id: &str, modified: i64) -> NoteWrite {
    NoteWrite {
        source_id: Some(id.to_string()),
        times: FileTimes {
            created_ms: None,
            modified_ms: Some(modified),
        },
        ..Default::default()
    }
}

fn vault_with(notes: &[(&str, &str)]) -> MemoryVaultWriter {
    let vault = MemoryVaultWriter::new();
    for (path, content) in notes {
        let times = FileTimes {
            created_ms: None,
            modified_ms: Some(1_000),
        };
        vault.write_file(path, content.as_bytes(), times).unwrap();
    }
    vault
}

fn text(vault: &MemoryVaultWriter, path: &str) -> String {
    String::from_utf8(vault.read_file(path).unwrap()).unwrap()
}

#[test]
fn a_note_renamed_in_the_source_updates_its_earlier_import() {
    let vault = vault_with(&[("Notes/Old.md", "---\nx-id: abc\n---\nold body")]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "Notes",
            "New",
            "new body",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert!(matches!(out, NoteOutcome::Updated { .. }), "{out:?}");
    assert_eq!(out.path(), "Notes/Old.md");
    assert_eq!(
        text(&vault, "Notes/Old.md"),
        "---\nx-id: abc\n---\nnew body"
    );
    assert!(!vault.exists("Notes/New.md"));
}

#[test]
fn the_id_follows_a_note_the_user_moved() {
    let vault = vault_with(&[("Elsewhere/Kept.md", "---\nx-id: abc\n---\nold")]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "Notes",
            "Kept",
            "new",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "Elsewhere/Kept.md");
    assert!(!vault.exists("Notes/Kept.md"));
}

#[test]
fn skip_leaves_the_renamed_note_alone() {
    let vault = vault_with(&[("Old.md", "---\nx-id: abc\n---\nold")]);
    let out = base(DuplicateHandling::Skip)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "New",
            "new",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert!(matches!(out, NoteOutcome::Skipped { .. }));
    assert_eq!(out.path(), "Old.md");
    assert!(!vault.exists("New.md"));
}

#[test]
fn a_note_at_the_path_with_another_id_is_another_note() {
    let vault = vault_with(&[("N.md", "---\nx-id: other\n---\ntheirs")]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "N",
            "ours",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert!(matches!(out, NoteOutcome::Created { .. }));
    assert_eq!(out.path(), "N 1.md");
    assert_eq!(text(&vault, "N.md"), "---\nx-id: other\n---\ntheirs");
}

#[test]
fn a_note_imported_before_ids_still_matches_by_path_and_gains_one() {
    let vault = vault_with(&[("N.md", "old")]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "N",
            "new",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "N.md");
    assert_eq!(text(&vault, "N.md"), "---\nx-id: abc\n---\nnew");
}

#[test]
fn a_duplicated_id_in_the_vault_matches_neither_copy() {
    // The user duplicated an imported note: picking either copy would be a
    // guess, so the id is ignored and the path decides.
    let vault = vault_with(&[
        ("A.md", "---\nx-id: abc\n---\na"),
        ("B.md", "---\nx-id: abc\n---\nb"),
    ]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "C",
            "c",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "C.md");
    assert_eq!(text(&vault, "A.md"), "---\nx-id: abc\n---\na");
    assert_eq!(text(&vault, "B.md"), "---\nx-id: abc\n---\nb");
}

#[test]
fn two_source_notes_with_one_id_never_share_a_file() {
    let vault = vault_with(&[("Old.md", "---\nx-id: abc\n---\nold")]);
    let b = base(DuplicateHandling::Update);
    let ctx = ImportContext::new();
    let first = b
        .write_note(&ctx, &vault, "", "One", "one", with_id("abc", 2_000))
        .unwrap();
    let second = b
        .write_note(&ctx, &vault, "", "Two", "two", with_id("abc", 2_000))
        .unwrap();
    assert_eq!(first.path(), "Old.md");
    assert_eq!(second.path(), "Two.md");
    assert!(text(&vault, "Old.md").ends_with("one"));
}

#[test]
fn a_hostile_source_id_is_ignored() {
    // A newline would end the frontmatter line and inject a property.
    let vault = MemoryVaultWriter::new();
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "N",
            "body",
            with_id("abc\nevil: true", 2_000),
        )
        .unwrap();
    assert_eq!(text(&vault, out.path()), "body");

    let huge = "a".repeat(crate::source_ids::MAX_SOURCE_ID_BYTES + 1);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "M",
            "body",
            with_id(&huge, 2_000),
        )
        .unwrap();
    assert_eq!(text(&vault, out.path()), "body");
}

#[test]
fn a_hostile_id_in_the_vault_matches_nothing() {
    let long = format!("---\nx-id: {}\n---\nold", "a".repeat(300));
    let vault = vault_with(&[("Old.md", &long)]);
    let out = base(DuplicateHandling::Update)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "New",
            "new",
            with_id(&"a".repeat(300), 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "New.md");
    assert_eq!(text(&vault, "Old.md"), long);
}

#[test]
fn create_copy_and_untracked_importers_ignore_ids() {
    let vault = vault_with(&[("Old.md", "---\nx-id: abc\n---\nold")]);
    let out = base(DuplicateHandling::CreateCopy)
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "New",
            "new",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "New.md");

    let untracked = ImporterBase::new(FormatId::Csv, &ImportOptions::default());
    let out = untracked
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "Plain",
            "body",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(text(&vault, out.path()), "body");
}

#[test]
fn saving_ids_can_be_turned_off_while_matching_stays() {
    let opts = ImportOptions {
        duplicates: DuplicateHandling::Update,
        ..Default::default()
    };
    let b = ImporterBase::new(FormatId::Csv, &opts).with_source_ids(ID, false);
    let vault = vault_with(&[("Old.md", "---\nx-id: abc\n---\nold")]);
    let out = b
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "Fresh",
            "body",
            with_id("zzz", 2_000),
        )
        .unwrap();
    assert_eq!(text(&vault, out.path()), "body");
    let out = b
        .write_note(
            &ImportContext::new(),
            &vault,
            "",
            "New",
            "new",
            with_id("abc", 2_000),
        )
        .unwrap();
    assert_eq!(out.path(), "Old.md");
}
