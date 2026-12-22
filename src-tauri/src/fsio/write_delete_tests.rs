//! `delete_at` refusals the plugin adapter's permanent delete relies on
//! (`adapter.remove` / `adapter.rmdir` in `src/js/obsidian/adapter.js`).

use super::{delete_at, rename_at, replace_file_at, write_file_at, VaultError};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn vault() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".jasper/plugins/mine")).unwrap();
    fs::create_dir_all(root.join(".jasper/plugins/other")).unwrap();
    fs::write(root.join(".jasper/plugins/other/main.js"), "x").unwrap();
    fs::write(root.join(".jasper/app.json"), "{}").unwrap();
    (tmp, root)
}

#[test]
fn permanent_empty_removes_only_an_empty_folder() {
    let (_tmp, root) = vault();
    fs::create_dir_all(root.join("empty")).unwrap();
    fs::create_dir_all(root.join("full")).unwrap();
    fs::write(root.join("full/a.md"), "x").unwrap();

    assert!(delete_at(&root, "full", "permanent-empty").is_err());
    assert!(
        root.join("full/a.md").is_file(),
        "a non-empty folder was removed"
    );
    assert!(matches!(
        delete_at(&root, "full/a.md", "permanent-empty"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(root.join("full/a.md").is_file(), "a file was removed");

    delete_at(&root, "empty", "permanent-empty").unwrap();
    assert!(!root.join("empty").exists());
    // Recursive is the plain permanent mode.
    delete_at(&root, "full", "permanent").unwrap();
    assert!(!root.join("full").exists());
}

#[test]
fn delete_refuses_the_app_folder_itself_in_every_mode() {
    let (_tmp, root) = vault();
    for rel in [".jasper", "./.jasper/", ".jasper/."] {
        for mode in ["permanent", "permanent-empty", "trash"] {
            assert!(
                delete_at(&root, rel, mode).is_err(),
                "{rel} deleted in mode {mode}"
            );
        }
    }
    assert!(
        root.join(".jasper/app.json").is_file(),
        ".jasper was deleted"
    );
    assert!(
        !root.join(".trash").exists(),
        ".jasper was moved to the trash"
    );
    // Its contents are not protected: a plugin removes its own data.
    delete_at(&root, ".jasper/plugins/mine", "permanent-empty").unwrap();
    assert!(!root.join(".jasper/plugins/mine").exists());
}

#[test]
fn delete_refuses_traversal_into_another_plugin_folder() {
    let (_tmp, root) = vault();
    for rel in [
        ".jasper/plugins/mine/../other",
        ".jasper/plugins/mine/../other/main.js",
        ".jasper/plugins/mine/../../..",
    ] {
        assert!(
            matches!(
                delete_at(&root, rel, "permanent"),
                Err(VaultError::InvalidPath(_))
            ),
            "{rel} was not refused"
        );
    }
    assert!(root.join(".jasper/plugins/other/main.js").is_file());
}

#[cfg(unix)]
#[test]
fn delete_refuses_a_link_to_the_app_folder_or_out_of_the_vault() {
    let (_tmp, root) = vault();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep.txt"), "x").unwrap();
    std::os::unix::fs::symlink(root.join(".jasper"), root.join(".alias")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("out")).unwrap();

    assert!(delete_at(&root, ".alias", "permanent").is_err());
    assert!(
        root.join(".jasper/app.json").is_file(),
        "deleted through a link"
    );
    assert!(matches!(
        delete_at(&root, "out", "permanent"),
        Err(VaultError::OutsideVault)
    ));
    assert!(
        outside.path().join("keep.txt").is_file(),
        "deleted outside the vault"
    );
}

// A link inside the vault is removed itself: deleting through it used to act
// on the canonical path, so a link to a folder took the folder's contents.
#[cfg(unix)]
#[test]
fn delete_removes_an_in_vault_link_not_its_target() {
    let (_tmp, root) = vault();
    fs::create_dir_all(root.join("folder")).unwrap();
    fs::write(root.join("folder/keep.md"), "x").unwrap();
    fs::write(root.join("real.md"), "x").unwrap();
    std::os::unix::fs::symlink(root.join("real.md"), root.join("file-link.md")).unwrap();
    std::os::unix::fs::symlink(root.join("folder"), root.join("dir-link")).unwrap();
    std::os::unix::fs::symlink(root.join("real.md"), root.join("trash-link.md")).unwrap();

    delete_at(&root, "file-link.md", "permanent").unwrap();
    delete_at(&root, "dir-link", "permanent").unwrap();
    delete_at(&root, "trash-link.md", "trash").unwrap();
    for gone in ["file-link.md", "dir-link", "trash-link.md"] {
        assert!(
            fs::symlink_metadata(root.join(gone)).is_err(),
            "{gone} still there"
        );
    }
    assert!(
        root.join("real.md").is_file(),
        "the link's target file was deleted"
    );
    assert!(
        root.join("folder/keep.md").is_file(),
        "the link's target folder was emptied"
    );
    assert!(
        fs::symlink_metadata(root.join(".trash/trash-link.md"))
            .unwrap()
            .file_type()
            .is_symlink(),
        "the trash holds the link, not its target"
    );
    // rmdir(path, false) on a link to a folder is refused, as Node's is.
    std::os::unix::fs::symlink(root.join("folder"), root.join("dir-link2")).unwrap();
    assert!(delete_at(&root, "dir-link2", "permanent-empty").is_err());
    assert!(root.join("folder/keep.md").is_file());
}

// Containment is checked where the link lives: a name reached through a
// folder link out of the vault is refused even when its target is back inside.
#[cfg(unix)]
#[test]
fn delete_refuses_a_link_whose_location_is_outside_the_vault() {
    let (_tmp, root) = vault();
    fs::write(root.join("real.md"), "x").unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(root.join("real.md"), outside.path().join("back.md")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("out")).unwrap();

    assert!(matches!(
        delete_at(&root, "out/back.md", "permanent"),
        Err(VaultError::OutsideVault)
    ));
    assert!(
        root.join("real.md").is_file(),
        "deleted through an outside link"
    );
    assert!(fs::symlink_metadata(outside.path().join("back.md")).is_ok());
}

// ── Atomic writes and renames ───────────────────────────

#[cfg(unix)]
#[test]
fn a_save_keeps_the_files_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, root) = vault();
    let note = root.join("private.md");
    fs::write(&note, "a").unwrap();
    fs::set_permissions(&note, fs::Permissions::from_mode(0o600)).unwrap();
    write_file_at(&root, "private.md", "b", Some(1_600_000_000_000)).unwrap();
    assert_eq!(fs::read_to_string(&note).unwrap(), "b");
    assert_eq!(note.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[test]
fn a_refused_mtime_leaves_the_old_text() {
    let (_tmp, root) = vault();
    fs::write(root.join("n.md"), "old").unwrap();
    assert!(write_file_at(&root, "n.md", "new", Some(u128::MAX)).is_err());
    assert_eq!(fs::read_to_string(root.join("n.md")).unwrap(), "old");
    assert!(names(&root).iter().all(|n| !n.contains("tmp")));
}

#[test]
fn a_save_is_refused_when_the_file_changed_since_the_edit_began() {
    let (_tmp, root) = vault();
    let path = root.join("n.md");
    let on_disk = || fs::read_to_string(&path).unwrap();
    fs::write(&path, "start").unwrap();
    let save = |text: &str, from: Option<&str>| replace_file_at(&root, "n.md", text, from, None);

    assert_eq!(save("mine", Some("start")), Ok(Some("start".into())));
    // Same length, so only the content tells them apart.
    fs::write(&path, "them").unwrap();
    assert_eq!(save("mine 2", Some("mine")), Err(VaultError::Changed));
    fs::write(&path, "longer than either").unwrap();
    assert_eq!(save("mine 2", Some("mine")), Err(VaultError::Changed));
    assert_eq!(on_disk(), "longer than either");
    assert!(names(&root).iter().all(|n| !n.contains("tmp")));

    // Already what the save would write: nothing to lose.
    fs::write(&path, "mine 2").unwrap();
    assert!(save("mine 2", Some("mine")).is_ok());
    // No expectation: write over anything, and still say what was there.
    assert_eq!(save("plugin", None), Ok(Some("mine 2".into())));
    fs::write(&path, [0xff, 0xfe]).unwrap();
    assert_eq!(save("text", None), Ok(None));
    fs::remove_file(&path).unwrap();
    assert_eq!(save("text", Some("text")), Err(VaultError::NotFound));
}

#[test]
fn a_note_over_the_read_cap_can_still_be_saved() {
    let (_tmp, root) = vault();
    let big = "x".repeat(super::MAX_TEXT_FILE_SIZE as usize + 1);
    fs::write(root.join("big.md"), &big).unwrap();
    assert!(replace_file_at(&root, "big.md", "small", Some(&big), None).is_ok());
    fs::write(root.join("big.md"), &big).unwrap();
    assert_eq!(
        replace_file_at(&root, "big.md", "small", None, None),
        Ok(None)
    );
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn a_case_only_rename_changes_the_name_on_disk() {
    let (_tmp, root) = vault();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(root.join("sub/foo.md"), "x").unwrap();
    let res = rename_at(&root, "sub/foo.md", "sub/Foo.md").unwrap();
    assert_eq!(names(&root.join("sub")), ["Foo.md"]);
    assert_eq!(
        (res.old_rel.as_str(), res.new_rel.as_str()),
        ("sub/foo.md", "sub/Foo.md")
    );
    let res = rename_at(&root, "sub", "Sub").unwrap();
    assert_eq!(res.new_rel, "Sub");
    assert!(names(&root).contains(&"Sub".to_string()));
    // Another note is never replaced, whatever its name's case.
    fs::write(root.join("a.md"), "a").unwrap();
    fs::write(root.join("B.md"), "b").unwrap();
    assert!(matches!(
        rename_at(&root, "a.md", "B.md"),
        Err(VaultError::AlreadyExists)
    ));
    assert_eq!(fs::read_to_string(root.join("B.md")).unwrap(), "b");
}

#[cfg(unix)]
#[test]
fn renaming_a_link_moves_the_link_not_its_target() {
    let (_tmp, root) = vault();
    fs::write(root.join("real.md"), "x").unwrap();
    std::os::unix::fs::symlink(root.join("real.md"), root.join("link.md")).unwrap();
    let res = rename_at(&root, "link.md", "moved.md").unwrap();
    assert_eq!(
        (res.old_rel.as_str(), res.new_rel.as_str()),
        ("link.md", "moved.md")
    );
    assert!(root.join("real.md").is_file());
    assert!(root
        .join("moved.md")
        .symlink_metadata()
        .unwrap()
        .is_symlink());
    // The link resolves to its target, which must not count as "same file".
    assert!(rename_at(&root, "moved.md", "real.md").is_err());
    assert_eq!(fs::read_to_string(root.join("real.md")).unwrap(), "x");
}
