// Folder drag-in import: recursive copy, symlink skip, hidden skip, caps,
// dedupe (never overwrite), containment, and the OS-drop allowlist.

use std::fs;
use std::path::{Path, PathBuf};

use jasper_lib::commands::folder_import::{record_dropped, take_dropped};
use jasper_lib::folder_import::{import_path, ExecOp, ImportLimits, DEFAULT_IMPORT_LIMITS};
use jasper_lib::{FileNode, VaultError};

fn vault() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::TempDir::new().unwrap();
    let root = d.path().canonicalize().unwrap();
    (d, root)
}

fn source() -> (tempfile::TempDir, PathBuf) {
    let d = tempfile::TempDir::new().unwrap();
    let src = d.path().join("Project");
    fs::create_dir_all(src.join("sub/deeper")).unwrap();
    fs::write(src.join("a.md"), "# A [[b]]").unwrap();
    fs::write(src.join("sub/b.md"), "# B").unwrap();
    fs::write(src.join("sub/deeper/c.png"), [0u8, 1, 2, 3]).unwrap();
    fs::write(src.join(".hidden.md"), "secret").unwrap();
    fs::create_dir_all(src.join(".git")).unwrap();
    fs::write(src.join(".git/config"), "x").unwrap();
    (d, src)
}

fn run(
    root: &Path,
    src: &Path,
    dest: &str,
    limits: &ImportLimits,
) -> Result<jasper_lib::folder_import::ImportReport, VaultError> {
    let r = root.to_path_buf();
    let mut exec = move |op: ExecOp| -> Result<FileNode, VaultError> { op.apply(&r) };
    import_path(root, src, dest, limits, &mut exec)
}

#[test]
fn imports_tree_recursively_skipping_hidden() {
    let (_v, root) = vault();
    let (_s, src) = source();
    let rep = run(&root, &src, "", &DEFAULT_IMPORT_LIMITS).unwrap();
    assert_eq!(rep.root_rel, "Project");
    assert_eq!(rep.files, 3);
    assert_eq!(rep.folders, 2);
    assert!(!rep.truncated);
    assert_eq!(
        fs::read_to_string(root.join("Project/a.md")).unwrap(),
        "# A [[b]]"
    );
    assert_eq!(
        fs::read(root.join("Project/sub/deeper/c.png")).unwrap(),
        vec![0, 1, 2, 3]
    );
    assert!(!root.join("Project/.hidden.md").exists());
    assert!(!root.join("Project/.git").exists());
    assert!(rep
        .skipped
        .iter()
        .any(|s| s.path == ".hidden.md" && s.reason == "hidden"));
    // Source untouched (read-only).
    assert!(src.join("a.md").exists());
}

#[test]
fn imports_into_subfolder_and_dedupes_top_folder() {
    let (_v, root) = vault();
    fs::create_dir_all(root.join("Inbox/Project")).unwrap();
    fs::write(root.join("Inbox/Project/a.md"), "ORIGINAL").unwrap();
    let (_s, src) = source();
    let rep = run(&root, &src, "Inbox", &DEFAULT_IMPORT_LIMITS).unwrap();
    assert_eq!(rep.root_rel, "Inbox/Project-2");
    // Never overwrites the existing note.
    assert_eq!(
        fs::read_to_string(root.join("Inbox/Project/a.md")).unwrap(),
        "ORIGINAL"
    );
    assert!(root.join("Inbox/Project-2/a.md").exists());
}

#[test]
fn single_file_drop_dedupes_name() {
    let (_v, root) = vault();
    fs::write(root.join("a.md"), "ORIGINAL").unwrap();
    let (_s, src) = source();
    let rep = run(&root, &src.join("a.md"), "", &DEFAULT_IMPORT_LIMITS).unwrap();
    assert_eq!(rep.root_rel, "a-2.md");
    assert_eq!(fs::read_to_string(root.join("a.md")).unwrap(), "ORIGINAL");
}

#[cfg(unix)]
#[test]
fn symlinks_are_skipped_not_followed() {
    let (_v, root) = vault();
    let (_s, src) = source();
    let outside = tempfile::TempDir::new().unwrap();
    fs::write(outside.path().join("secret.txt"), "TOP SECRET").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), src.join("link.txt")).unwrap();
    std::os::unix::fs::symlink(outside.path(), src.join("linkdir")).unwrap();
    let rep = run(&root, &src, "", &DEFAULT_IMPORT_LIMITS).unwrap();
    assert!(!root.join("Project/link.txt").exists());
    assert!(!root.join("Project/linkdir").exists());
    let reasons: Vec<_> = rep
        .skipped
        .iter()
        .filter(|s| s.reason == "symlink")
        .collect();
    assert_eq!(reasons.len(), 2);
    // A symlink as the dropped item itself is rejected outright.
    let err = run(&root, &src.join("link.txt"), "", &DEFAULT_IMPORT_LIMITS);
    assert!(matches!(err, Err(VaultError::InvalidPath(_))));
}

#[test]
fn file_count_cap_truncates_with_report() {
    let (_v, root) = vault();
    let (_s, src) = source();
    let limits = ImportLimits {
        max_files: 2,
        ..DEFAULT_IMPORT_LIMITS
    };
    let rep = run(&root, &src, "", &limits).unwrap();
    assert_eq!(rep.files, 2);
    assert!(rep.truncated);
    assert!(rep.skipped.iter().any(|s| s.reason == "limit"));
}

#[test]
fn byte_and_depth_caps() {
    let (_v, root) = vault();
    let (_s, src) = source();
    let limits = ImportLimits {
        max_bytes: 5,
        ..DEFAULT_IMPORT_LIMITS
    };
    let rep = run(&root, &src, "", &limits).unwrap();
    assert!(rep.bytes <= 5);
    assert!(rep.truncated);

    let (_v2, root2) = vault();
    let limits = ImportLimits {
        max_depth: 1,
        ..DEFAULT_IMPORT_LIMITS
    };
    let rep = run(&root2, &src, "", &limits).unwrap();
    assert!(rep
        .skipped
        .iter()
        .any(|s| s.path == "sub/deeper" && s.reason == "too_deep"));
    assert!(!root2.join("Project/sub/deeper").exists());
}

#[test]
fn rejects_escape_targets_and_vault_overlap() {
    let (_v, root) = vault();
    let (_s, src) = source();
    assert!(run(&root, &src, "../elsewhere", &DEFAULT_IMPORT_LIMITS).is_err());
    assert!(run(&root, &src, "/tmp", &DEFAULT_IMPORT_LIMITS).is_err());
    fs::create_dir_all(root.join("Inner")).unwrap();
    // Importing a folder that lives inside the vault is refused.
    assert!(run(&root, &root.join("Inner"), "", &DEFAULT_IMPORT_LIMITS).is_err());
}

#[test]
fn drop_allowlist_is_single_use() {
    let p = PathBuf::from("/definitely/dropped/path-for-test");
    assert!(!take_dropped(&p));
    record_dropped(std::slice::from_ref(&p));
    assert!(take_dropped(&p));
    assert!(!take_dropped(&p), "one import per drop");
}
