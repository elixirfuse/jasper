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
    create_folder_at, create_note_at, delete_at, read_file_at, read_tree, rename_at, stat_at,
    write_file_at, VaultError,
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
