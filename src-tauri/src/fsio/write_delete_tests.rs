//! `delete_at` refusals the plugin adapter's permanent delete relies on
//! (`adapter.remove` / `adapter.rmdir` in `src/js/obsidian/adapter.js`).

use super::{delete_at, VaultError};
use std::fs;
use std::path::PathBuf;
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
