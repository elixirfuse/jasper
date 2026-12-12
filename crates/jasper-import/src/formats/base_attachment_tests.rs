//! Attachment placement across re-imports: an earlier import's copy is
//! recognised by its creation time and updated in place, never duplicated
//! as one more sibling per run, and an unrelated same-named file is never
//! touched.

use super::*;
use crate::vault::{FsVaultWriter, MemoryVaultWriter};

fn make_base(duplicates: DuplicateHandling) -> ImporterBase {
    let opts = ImportOptions {
        duplicates,
        ..Default::default()
    };
    ImporterBase::new(FormatId::Csv, &opts)
}

fn times(created: i64, modified: i64) -> FileTimes {
    FileTimes {
        created_ms: Some(created),
        modified_ms: Some(modified),
    }
}

fn attach(base: &ImporterBase, vault: &dyn VaultWriter, bytes: &[u8], times: FileTimes) -> String {
    base.write_attachment(
        &ImportContext::new(),
        vault,
        "Media",
        "img.png",
        bytes,
        times,
    )
    .unwrap()
    .unwrap()
}

/// A vault holding `Media/img.png` as an earlier import left it.
fn vault_with(bytes: &[u8], times: FileTimes) -> MemoryVaultWriter {
    let vault = MemoryVaultWriter::new();
    vault.write_file("Media/img.png", bytes, times).unwrap();
    vault
}

#[test]
fn update_rewrites_a_changed_attachment_in_place() {
    // Regression: each re-import of a changed image added `img 1.png`,
    // `img 2.png`, ... and the old copies piled up.
    let vault = vault_with(b"old", times(1_000, 2_000));
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"new", times(1_000, 3_000));
    assert_eq!(path, "Media/img.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"new");
    assert_eq!(vault.file_count(), 1);
    assert_eq!(vault.modified_ms("Media/img.png"), Some(3_000));
}

#[test]
fn skip_leaves_a_stale_attachment_as_it_is() {
    let vault = vault_with(b"old", times(1_000, 2_000));
    let base = make_base(DuplicateHandling::Skip);
    let path = attach(&base, &vault, b"new", times(1_000, 3_000));
    assert_eq!(path, "Media/img.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"old");
    assert_eq!(vault.file_count(), 1);
}

#[test]
fn an_attachment_edited_in_the_vault_since_is_kept() {
    // Newer in the vault than in the source: the user's edit wins, and the
    // note embeds that copy rather than a fresh sibling.
    let vault = vault_with(b"edited", times(1_000, 9_000));
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"source", times(1_000, 3_000));
    assert_eq!(path, "Media/img.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"edited");
    assert_eq!(vault.file_count(), 1);
}

#[test]
fn an_unrelated_file_with_the_name_is_never_touched() {
    let vault = vault_with(b"theirs", times(5, 9_000));
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"ours", times(1_000, 3_000));
    assert_eq!(path, "Media/img 1.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"theirs");
    assert_eq!(vault.read_file("Media/img 1.png").unwrap(), b"ours");
}

#[test]
fn unknown_creation_times_never_overwrite() {
    // Nothing proves the file is this attachment, so it is passed over.
    let vault = vault_with(b"theirs", FileTimes::default());
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"ours", times(1_000, 3_000));
    assert_eq!(path, "Media/img 1.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"theirs");

    let vault = vault_with(b"theirs", times(1_000, 2_000));
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"ours", FileTimes::default());
    assert_eq!(path, "Media/img 1.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"theirs");
}

#[test]
fn an_attachment_that_landed_on_a_sibling_is_found_there_again() {
    // `img.png` belongs to something else, so the first import used
    // `img 1.png`. Re-imports must find it there, not add `img 2.png`.
    let vault = vault_with(b"theirs", times(5, 9_000));
    vault
        .write_file("Media/img 1.png", b"ours", times(1_000, 2_000))
        .unwrap();

    let base = make_base(DuplicateHandling::Update);
    assert_eq!(
        attach(&base, &vault, b"ours", times(1_000, 2_000)),
        "Media/img 1.png"
    );
    assert_eq!(vault.file_count(), 2);

    let base = make_base(DuplicateHandling::Update);
    assert_eq!(
        attach(&base, &vault, b"changed", times(1_000, 3_000)),
        "Media/img 1.png"
    );
    assert_eq!(vault.read_file("Media/img 1.png").unwrap(), b"changed");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"theirs");
    assert_eq!(vault.file_count(), 2);
}

#[test]
fn identical_bytes_on_a_sibling_are_shared_without_times() {
    let vault = vault_with(b"theirs", FileTimes::default());
    vault
        .write_file("Media/img 1.png", b"ours", FileTimes::default())
        .unwrap();
    let base = make_base(DuplicateHandling::Update);
    let path = attach(&base, &vault, b"ours", FileTimes::default());
    assert_eq!(path, "Media/img 1.png");
    assert_eq!(vault.file_count(), 2);
}

#[test]
fn create_copy_never_reuses_differing_bytes() {
    let vault = vault_with(b"old", times(1_000, 2_000));
    let base = make_base(DuplicateHandling::CreateCopy);
    let path = attach(&base, &vault, b"new", times(1_000, 3_000));
    assert_eq!(path, "Media/img 1.png");
    assert_eq!(vault.read_file("Media/img.png").unwrap(), b"old");
}

#[test]
fn a_stale_copy_is_not_taken_twice_in_one_run() {
    // Two different source attachments both named img.png, both with the
    // earlier import's creation time: the first takes the stale copy, the
    // second must not overwrite what the first just wrote.
    let vault = vault_with(b"old", times(1_000, 2_000));
    let base = make_base(DuplicateHandling::Update);
    let first = attach(&base, &vault, b"one", times(1_000, 3_000));
    let second = attach(&base, &vault, b"two", times(1_000, 3_000));
    assert_eq!(first, "Media/img.png");
    assert_ne!(first, second);
    assert_eq!(vault.read_file(&first).unwrap(), b"one");
    assert_eq!(vault.read_file(&second).unwrap(), b"two");
}

#[test]
fn one_attachment_referenced_twice_is_shared_wherever_it_landed() {
    let vault = vault_with(b"theirs", times(5, 9_000));
    let base = make_base(DuplicateHandling::Update);
    let first = attach(&base, &vault, b"ours", times(1_000, 2_000));
    let again = attach(&base, &vault, b"ours", times(1_000, 2_000));
    assert_eq!(first, "Media/img 1.png");
    assert_eq!(again, first);
    assert_eq!(vault.file_count(), 2);
}

#[test]
fn many_same_named_attachments_place_linearly() {
    let vault = MemoryVaultWriter::new();
    let base = make_base(DuplicateHandling::Update);
    let n = 4_000u32;
    let started = std::time::Instant::now();
    for i in 0..n {
        attach(&base, &vault, &i.to_le_bytes(), FileTimes::default());
    }
    assert_eq!(vault.file_count(), n as usize);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

/// The disk vault stamps and reads back creation times on macOS and
/// Windows, which is what lets a re-import recognise its own attachment.
#[cfg(any(target_os = "macos", windows))]
#[test]
fn a_disk_vault_recognises_its_earlier_attachment() {
    let root = std::env::temp_dir().join(format!(
        "jasper-import-attach-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let vault = FsVaultWriter::new(&root);
    let created = 1_600_000_000_000;

    let base = make_base(DuplicateHandling::Update);
    let first = attach(&base, &vault, b"old", times(created, created + 1_000));
    assert_eq!(vault.created_ms(&first), Some(created));

    let base = make_base(DuplicateHandling::Update);
    let second = attach(&base, &vault, b"new", times(created, created + 2_000));
    assert_eq!(second, first);
    assert_eq!(vault.read_file(&first).unwrap(), b"new");
    assert_eq!(vault.list_dir("Media"), vec!["img.png".to_string()]);
    std::fs::remove_dir_all(&root).ok();
}
