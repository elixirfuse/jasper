//! `list_dir_at`: the plugin adapter's `list()` (`src/js/obsidian/adapter.js`).

use super::{list_dir_at, list_dir_capped, DirListing};
use jasper_core::security::VaultError;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

fn vault() -> (TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".jasper/icons/pack")).unwrap();
    fs::write(root.join(".jasper/icons/a.svg"), "<svg/>").unwrap();
    fs::create_dir_all(root.join("Notes")).unwrap();
    fs::write(root.join("Notes/n.md"), "hello").unwrap();
    fs::write(root.join("Top.md"), "x").unwrap();
    (tmp, root)
}

fn names(l: &DirListing) -> Vec<(String, &'static str)> {
    l.entries.iter().map(|e| (e.name.clone(), e.kind)).collect()
}

#[test]
fn lists_one_folder_dot_folders_included() {
    let (_tmp, root) = vault();
    let icons = list_dir_at(&root, ".jasper/icons").unwrap();
    assert_eq!(
        names(&icons),
        vec![("a.svg".into(), "file"), ("pack".into(), "folder")]
    );
    assert!(!icons.truncated);
    assert_eq!(icons.entries[0].size, 6);
    assert!(icons.entries[0].mtime_ms > 0);

    // The root, by "" or ".": dot-folders are listed like Obsidian's adapter.
    for rel in ["", ".", "./"] {
        assert_eq!(
            names(&list_dir_at(&root, rel).unwrap()),
            vec![
                (".jasper".into(), "folder"),
                ("Notes".into(), "folder"),
                ("Top.md".into(), "file"),
            ],
            "{rel:?}"
        );
    }
    assert_eq!(
        names(&list_dir_at(&root, "Notes/").unwrap()),
        vec![("n.md".into(), "file")]
    );
}

#[test]
fn refuses_paths_outside_the_vault_files_and_missing_folders() {
    let (_tmp, root) = vault();
    for rel in ["..", "../x", "Notes/../..", "/etc", "Notes/../../x"] {
        assert!(
            matches!(list_dir_at(&root, rel), Err(VaultError::InvalidPath(_))),
            "{rel} was not refused"
        );
    }
    assert!(matches!(
        list_dir_at(&root, "Top.md"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        list_dir_at(&root, "Nope"),
        Err(VaultError::NotFound)
    ));
}

#[cfg(unix)]
#[test]
fn refuses_a_folder_link_out_of_the_vault_and_skips_escaping_entries() {
    let (_tmp, root) = vault();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "x").unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("out")).unwrap();
    std::os::unix::fs::symlink(
        outside.path().join("secret.txt"),
        root.join("Notes/leak.txt"),
    )
    .unwrap();
    // A visible name that leads into the app folder: reads refuse it too.
    std::os::unix::fs::symlink(root.join(".jasper"), root.join("Notes/cfg")).unwrap();
    // An in-vault link is listed as what it points to.
    std::os::unix::fs::symlink(root.join("Top.md"), root.join("Notes/top-link.md")).unwrap();
    std::os::unix::fs::symlink(root.join("gone.md"), root.join("Notes/dangling.md")).unwrap();

    assert!(matches!(
        list_dir_at(&root, "out"),
        Err(VaultError::OutsideVault)
    ));
    assert_eq!(
        names(&list_dir_at(&root, "Notes").unwrap()),
        vec![("n.md".into(), "file"), ("top-link.md".into(), "file")]
    );
}

#[test]
fn stops_at_the_entry_cap() {
    let (_tmp, root) = vault();
    fs::create_dir_all(root.join("many")).unwrap();
    for i in 0..5 {
        fs::write(root.join(format!("many/{i}.md")), "").unwrap();
    }
    let capped = list_dir_capped(&root, "many", 3).unwrap();
    assert!(capped.truncated);
    assert_eq!(capped.entries.len(), 3);
    let all = list_dir_capped(&root, "many", 5).unwrap();
    assert!(!all.truncated);
    assert_eq!(all.entries.len(), 5);
}
