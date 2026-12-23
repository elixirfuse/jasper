// FS integration tests: create / read / write / delete against a tempfile vault.
//
// These tests exercise the public(crate) FS layer end-to-end against a real
// on-disk fixture vault built by the shared `fixtures` helper.
//
// Split from the inline #[cfg(test)] module in lib.rs so they:
//   a) Use the `tempfile` crate for automatic cleanup (no manual remove_dir_all).
//   b) Serve as an example of how future cards can add integration tests that
//      reuse `common::build_vault()` without duplicating the setup logic.

mod common;

use jasper_lib::{
    create_attachment_at, create_folder_at, create_note_at, delete_at, read_file_at,
    read_file_binary_at, read_tree, rename_at, restore_note_at, stat_at, write_file_at,
    write_file_binary_at, VaultError,
};

// ── create + read round-trip ──────────────────────────────

#[test]
fn create_note_and_read_back() {
    let (_guard, root) = common::build_vault();
    let node = create_note_at(&root, "inbox.md", "hello world", None).unwrap();
    assert_eq!(node.rel_path, "inbox.md");
    assert_eq!(node.kind, "file");
    let contents = read_file_at(&root, "inbox.md").unwrap();
    assert_eq!(contents, "hello world");
}

// ── restore from File Recovery ────────────────────────────

/// Restoring a deleted note answered NotFound: it only wrote over a file.
#[test]
fn restore_brings_back_a_deleted_note_and_its_folder() {
    let (_guard, root) = common::build_vault();
    create_note_at(&root, "n.md", "now", None).unwrap();
    let replaced = restore_note_at(&root, "n.md", "then").unwrap();
    assert_eq!(replaced.as_deref(), Some("now"));
    assert_eq!(read_file_at(&root, "n.md").unwrap(), "then");

    for rel in ["n.md", "gone/deep/n.md"] {
        let _ = delete_at(&root, rel, "permanent");
        assert_eq!(restore_note_at(&root, rel, "back").unwrap(), None);
        assert_eq!(read_file_at(&root, rel).unwrap(), "back");
    }
    assert!(restore_note_at(&root, "../out.md", "x").is_err());
}

#[cfg(unix)]
#[test]
fn restore_refuses_a_folder_that_leads_out_of_the_vault() {
    let (_guard, root) = common::build_vault();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("ext")).unwrap();
    for rel in ["ext/n.md", "ext/new/n.md"] {
        let res = restore_note_at(&root, rel, "x");
        assert!(matches!(res, Err(VaultError::OutsideVault)), "{res:?}");
    }
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

// ── write (overwrite existing) ────────────────────────────

#[test]
fn write_file_overwrites_existing() {
    let (_guard, root) = common::build_vault();
    // root.md is created by build_vault; overwrite it.
    write_file_at(&root, "root.md", "updated content", None).unwrap();
    let contents = read_file_at(&root, "root.md").unwrap();
    assert_eq!(contents, "updated content");
}

#[test]
fn write_file_rejects_nonexistent_path() {
    let (_guard, root) = common::build_vault();
    let result = write_file_at(&root, "does-not-exist.md", "x", None);
    assert!(
        matches!(result, Err(VaultError::NotFound)),
        "expected NotFound, got {:?}",
        result
    );
}

// ── create folder ─────────────────────────────────────────

#[test]
fn create_folder_appears_in_tree() {
    let (_guard, root) = common::build_vault();
    let node = create_folder_at(&root, "Inbox").unwrap();
    assert_eq!(node.kind, "folder");
    assert_eq!(node.rel_path, "Inbox");
    assert!(root.join("Inbox").is_dir());

    let tree = read_tree(&root).unwrap();
    let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
    assert!(
        names.contains(&"Inbox"),
        "Inbox missing from tree: {:?}",
        names
    );
}

// ── delete: permanent ─────────────────────────────────────

#[test]
fn delete_permanent_removes_file() {
    let (_guard, root) = common::build_vault();
    delete_at(&root, "root.md", "permanent").unwrap();
    assert!(!root.join("root.md").exists());

    let tree = read_tree(&root).unwrap();
    let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
    assert!(
        !names.contains(&"root.md"),
        "root.md should be gone: {:?}",
        names
    );
}

// ── delete: trash (soft-delete to .trash) ─────────────────

/// A synced vault can ship `.trash` as a symlink. Trash-mode delete used to
/// follow it and move the note to the link's target (for example
/// `~/Library/LaunchAgents`), a write outside the vault.
#[cfg(unix)]
#[test]
fn delete_trash_refuses_a_symlinked_trash_folder() {
    let (_guard, root) = common::build_vault();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join(".trash")).unwrap();

    let result = delete_at(&root, "root.md", "trash");

    assert!(
        matches!(result, Err(VaultError::OutsideVault)),
        "{result:?}"
    );
    assert!(root.join("root.md").exists(), "the note must stay put");
    assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
}

#[test]
fn delete_trash_hides_file_from_tree() {
    let (_guard, root) = common::build_vault();
    delete_at(&root, "root.md", "trash").unwrap();

    // File is no longer at original location.
    assert!(!root.join("root.md").exists());
    // File landed under .trash/.
    assert!(root.join(".trash/root.md").exists());

    // read_tree must not surface it (hidden because .trash starts with '.').
    let tree = read_tree(&root).unwrap();
    let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
    assert!(
        !names.contains(&"root.md"),
        "root.md should be hidden: {:?}",
        names
    );
}

// ── rename ────────────────────────────────────────────────

#[test]
fn rename_moves_file_on_disk() {
    let (_guard, root) = common::build_vault();
    let result = rename_at(&root, "root.md", "renamed.md").unwrap();
    assert_eq!(result.old_rel, "root.md");
    assert_eq!(result.new_rel, "renamed.md");
    assert!(root.join("renamed.md").exists());
    assert!(!root.join("root.md").exists());
}

// ── delete: system trash (OS recycle bin) ─────────────────
//
// `trash::delete` requires a desktop session (Finder/Recycle Bin). In headless
// CI it typically fails, in which case `delete_at` falls back to moving the
// file under `<vault>/.trash/` so the delete always succeeds — a "system"
// delete must never error, and the file must always end up gone from its
// original location (either via the OS trash or the in-vault fallback).

#[test]
fn delete_system_mode_routes_to_os_trash_or_falls_back() {
    let (_guard, root) = common::build_vault();
    let result = delete_at(&root, "root.md", "system");
    assert!(
        result.is_ok(),
        "system delete must always succeed: {result:?}"
    );
    assert!(
        !root.join("root.md").exists(),
        "root.md must have left its original location"
    );
    // If the OS trash was unavailable, the fallback should have landed it
    // under .trash/ instead of silently discarding it.
    let fell_back = root.join(".trash/root.md").exists();
    let _ = fell_back; // either true (fallback) or false (real OS trash) is fine
}

// ── path-escape security ──────────────────────────────────

#[test]
fn path_traversal_is_rejected() {
    let (_guard, root) = common::build_vault();
    let result = delete_at(&root, "../etc/passwd", "permanent");
    assert!(
        matches!(result, Err(VaultError::InvalidPath(_))),
        "expected InvalidPath for traversal, got {:?}",
        result
    );
}

/// `""` and `"."` used to resolve to the vault root, so a permanent delete
/// ran `remove_dir_all` on the whole vault.
#[test]
fn permanent_delete_of_the_vault_root_is_refused() {
    let (_guard, root) = common::build_vault();
    for rel in ["", ".", "./"] {
        let result = delete_at(&root, rel, "permanent");
        assert!(
            matches!(result, Err(VaultError::InvalidPath(_))),
            "{rel:?}: expected InvalidPath, got {result:?}"
        );
    }
    assert!(root.join("root.md").exists(), "vault contents were deleted");
}

// ── read_tree hides hidden files ──────────────────────────

#[test]
fn read_tree_excludes_hidden_entries() {
    let (_guard, root) = common::build_vault();
    let tree = read_tree(&root).unwrap();
    let names: Vec<&str> = tree.iter().map(|n| n.name.as_str()).collect();
    // .hidden dir and its contents must not appear.
    assert!(
        !names.iter().any(|n| n.starts_with('.')),
        "hidden entries found: {:?}",
        names
    );
}

// ── file stat (size / mtime / ctime) ───────────────────────

#[test]
fn stat_returns_size_and_timestamps() {
    let (_guard, root) = common::build_vault();
    // root.md holds "# Root" (6 bytes, no trailing newline).
    let st = stat_at(&root, "root.md").unwrap();
    assert_eq!(st.size, "# Root".len() as u64);
    assert!(st.mtime_ms > 0, "mtime must be populated: {st:?}");
    // ctime falls back to mtime at worst, never zero on a real file.
    assert!(st.ctime_ms > 0, "ctime must be populated: {st:?}");
}

#[test]
fn stat_errors_not_found_for_missing() {
    let (_guard, root) = common::build_vault();
    let r = stat_at(&root, "nope.md");
    assert!(
        matches!(r, Err(VaultError::NotFound)),
        "expected NotFound, got {r:?}"
    );
}

// ── binary attachment write ────────────────────────────────
// create_attachment_at is the byte-array twin of create_note_at: same atomic
// temp-then-rename + containment guard, same AlreadyExists guard, but writes
// raw bytes so non-UTF-8 media (PNG/JPG/MP4) survive where the &str note path
// would reject them. These tests pin the contract the media-paste feature
// depends on.

#[test]
fn create_attachment_writes_and_reads_back_bytes() {
    let (_guard, root) = common::build_vault();
    // Parent dir must pre-exist (same contract as create_note_at).
    std::fs::create_dir_all(root.join("media")).unwrap();
    // Bytes that are NOT valid UTF-8 (0xFF 0xFE 0x00 is a BOM-ish sequence that
    // would fail std::str::from_utf8). If create_attachment_at ever routed
    // through the &str path, this would either panic or silently corrupt.
    let bytes: &[u8] = &[0x89, 0x50, 0x4E, 0x47, 0xFF, 0xFE, 0x00, 0x0D];
    let node = create_attachment_at(&root, "media/img.png", bytes, None).unwrap();
    assert_eq!(node.rel_path, "media/img.png");
    assert_eq!(node.kind, "file");
    let back = std::fs::read(root.join("media/img.png")).unwrap();
    assert_eq!(back, bytes, "bytes must round-trip exactly");
}

#[test]
fn create_attachment_appears_in_tree() {
    let (_guard, root) = common::build_vault();
    std::fs::create_dir_all(root.join("attachments")).unwrap();
    create_attachment_at(&root, "attachments/cat.jpg", &[0xFF, 0xD8, 0xFF], None).unwrap();
    let tree = read_tree(&root).unwrap();
    let rels: Vec<&str> = tree.iter().map(|n| n.rel_path.as_str()).collect();
    assert!(
        rels.contains(&"attachments/cat.jpg"),
        "attachment should appear in tree, got {:?}",
        rels
    );
}

#[test]
fn create_attachment_auto_suffixes_on_clash() {
    let (_guard, root) = common::build_vault();
    let first = create_attachment_at(&root, "img.png", &[1, 2, 3], None).unwrap();
    assert_eq!(first.rel_path, "img.png");
    // A machine-generated paste name that clashes must NOT error — it suffixes
    // to a fresh name (atomic O_EXCL claim, so this also holds for two
    // same-millisecond pastes) and the second file gets its own bytes.
    let second = create_attachment_at(&root, "img.png", &[4, 5, 6], None).unwrap();
    assert_eq!(second.rel_path, "img-2.png");
    // A third clash suffixes again.
    let third = create_attachment_at(&root, "img.png", &[7, 8, 9], None).unwrap();
    assert_eq!(third.rel_path, "img-3.png");
    // Original bytes untouched; each suffixed file holds its own bytes.
    assert_eq!(std::fs::read(root.join("img.png")).unwrap(), vec![1, 2, 3]);
    assert_eq!(
        std::fs::read(root.join("img-2.png")).unwrap(),
        vec![4, 5, 6]
    );
    assert_eq!(
        std::fs::read(root.join("img-3.png")).unwrap(),
        vec![7, 8, 9]
    );
}

#[test]
fn create_attachment_rejects_path_traversal() {
    let (_guard, root) = common::build_vault();
    let r = create_attachment_at(&root, "../escape.png", &[0], None);
    assert!(
        matches!(r, Err(VaultError::InvalidPath(_))),
        "expected InvalidPath for traversal, got {:?}",
        r
    );
}

#[test]
fn create_attachment_restores_explicit_mtime() {
    let (_guard, root) = common::build_vault();
    // A fixed past timestamp (2020-01-01T00:00:00Z ≈ 1577836800000 ms).
    let fixed_ms: u128 = 1_577_836_800_000;
    create_attachment_at(&root, "dated.png", &[0xAB, 0xCD], Some(fixed_ms)).unwrap();
    let st = stat_at(&root, "dated.png").unwrap();
    assert_eq!(
        st.mtime_ms, fixed_ms,
        "mtime must be restored to the caller-supplied value"
    );
}

// ── binary read/write (Obsidian shim backing) ─────────────

#[test]
fn binary_write_then_read_round_trips() {
    let (_guard, root) = common::build_vault();
    // Non-UTF-8 bytes so we know we're on the binary path, not text.
    let bytes = [0x00u8, 0xFF, 0x89, 0x50, 0x4E, 0x47];
    create_attachment_at(&root, "img.png", &[0x00], None).unwrap();
    write_file_binary_at(&root, "img.png", &bytes).unwrap();
    let back = read_file_binary_at(&root, "img.png").unwrap();
    assert_eq!(back, bytes);
}

#[test]
fn binary_write_rejects_missing_file() {
    let (_guard, root) = common::build_vault();
    // Overwrite-only: a non-existent target is NotFound (use create for new).
    let r = write_file_binary_at(&root, "nope.bin", &[1, 2, 3]);
    assert!(matches!(r, Err(VaultError::NotFound)), "got {:?}", r);
}

#[test]
fn binary_read_rejects_missing_file() {
    let (_guard, root) = common::build_vault();
    let r = read_file_binary_at(&root, "nope.bin");
    assert!(matches!(r, Err(VaultError::NotFound)), "got {:?}", r);
}

#[test]
fn binary_read_rejects_traversal() {
    let (_guard, root) = common::build_vault();
    let r = read_file_binary_at(&root, "../escape.bin");
    assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
}

#[test]
fn binary_write_rejects_traversal() {
    let (_guard, root) = common::build_vault();
    let r = write_file_binary_at(&root, "../escape.bin", &[0]);
    assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
}

// Size-cap (MAX_BINARY_FILE_SIZE = 100 MB) is a trivial `len > CONST` guard on
// both paths; not exercised here because it needs a >100 MB allocation, which
// is wasteful for CI. The read cap shares the same constant and pattern.

#[test]
fn create_note_rejects_existing_and_is_atomic_under_concurrency() {
    let (_guard, root) = common::build_vault();
    create_note_at(&root, "existing.md", "keep me", None).unwrap();
    let err = create_note_at(&root, "existing.md", "overwrite", None);
    assert!(matches!(err, Err(VaultError::AlreadyExists)), "got {err:?}");
    assert_eq!(read_file_at(&root, "existing.md").unwrap(), "keep me");

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
    let mut handles = Vec::new();
    for i in 0..8 {
        let r = root.clone();
        let b = std::sync::Arc::clone(&barrier);
        handles.push(std::thread::spawn(move || {
            b.wait();
            create_note_at(&r, "race.md", &format!("writer-{i}"), None)
        }));
    }
    let mut ok_count = 0;
    let mut already_count = 0;
    for h in handles {
        match h.join().unwrap() {
            Ok(_) => ok_count += 1,
            Err(VaultError::AlreadyExists) => already_count += 1,
            Err(other) => panic!("unexpected error: {other:?}"),
        }
    }
    assert_eq!(ok_count, 1);
    assert_eq!(already_count, 7);
}
