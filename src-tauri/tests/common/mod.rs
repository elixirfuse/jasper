// Shared vault fixture helper for integration tests.
//
// This module is re-exported from each integration test file via `mod fixtures;`
// (Rust integration tests under tests/ can share helpers this way).
//
// `build_vault()` returns a `tempfile::TempDir`; the dir is auto-cleaned when
// the guard is dropped at the end of each test.

use std::path::PathBuf;

/// Create a canonical, throwaway vault with a predictable layout:
///
/// ```text
/// <tempdir>/
///   root.md          "# Root"
///   Notes/
///     Welcome.md     "# Welcome\n\nSome text [[Ideas]] and #mytag"
///   .hidden/
///     secret.md      "x"   <- excluded by is_hidden
/// ```
///
/// Returns (`TempDir`, canonical root `PathBuf`).
/// The `TempDir` guard MUST be kept alive for the duration of the test.
// Shared helper: not every suite that pulls in `mod common` calls it
// (search_integration builds its own corpus), so allow dead_code.
#[allow(dead_code)]
pub fn build_vault() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::TempDir::new().expect("create temp vault dir");
    let root = dir.path();

    std::fs::create_dir_all(root.join("Notes")).unwrap();
    std::fs::write(root.join("root.md"), "# Root").unwrap();
    std::fs::write(
        root.join("Notes/Welcome.md"),
        "# Welcome\n\nSome text [[Ideas]] and #mytag",
    )
    .unwrap();
    // Hidden dir — should be skipped by read_tree.
    std::fs::create_dir_all(root.join(".hidden")).unwrap();
    std::fs::write(root.join(".hidden/secret.md"), "x").unwrap();

    let canonical = root.canonicalize().expect("canonicalize vault root");
    (dir, canonical)
}
