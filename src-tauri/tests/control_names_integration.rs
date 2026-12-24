//! Control characters in names. Windows refuses U+0001 to U+001F in any name,
//! so the app gives none to a new file or folder. A file that already has one
//! (made elsewhere, or by an older version) must stay in reach: the user has to
//! open it, rename it away or delete it, and macOS makes `Icon\r` by itself.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jasper_import::{FileTimes, ImportContext, VaultWriter};
use jasper_lib::cli::ops::{execute_op, TemplateCfg, VaultOp};
use jasper_lib::import_bridge::BridgeWriter;
use jasper_lib::{
    create_attachment_at, create_folder_at, create_note_at, read_file_at, rename_at, VaultError,
};

/// Every path under `root`, so a test can say that nothing was made.
fn paths(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut todo = vec![root.to_path_buf()];
    while let Some(dir) = todo.pop() {
        for entry in fs::read_dir(dir).unwrap().map(Result::unwrap) {
            if entry.file_type().unwrap().is_dir() {
                todo.push(entry.path());
            }
            out.push(entry.path());
        }
    }
    out.sort();
    out
}

fn refused<T: std::fmt::Debug>(what: &str, res: Result<T, VaultError>) {
    match res {
        Err(VaultError::InvalidPath(why)) => {
            assert!(why.contains("control character"), "{what}: {why}");
            assert!(!why.chars().any(char::is_control), "{what}: {why:?}");
        }
        other => panic!("{what}: {other:?}"),
    }
}

#[test]
fn a_new_name_with_a_control_character_is_refused_and_nothing_changes() {
    let (_guard, root) = common::build_vault();
    create_note_at(&root, "twice.md", "my text", None).unwrap();
    let before = paths(&root);
    for bad in ["\u{4} twice", "tab\there", "Icon\r", "\u{1f}"] {
        let md = format!("{bad}.md");
        refused("rename", rename_at(&root, "twice.md", &md));
        refused("note", create_note_at(&root, &md, "x", None));
        refused("folder", create_folder_at(&root, bad));
        refused("attachment", create_attachment_at(&root, &md, b"x", None));
        // The parent folders of an attachment are made on the way.
        let nested = format!("new/{bad}/a.png");
        refused("parent", create_attachment_at(&root, &nested, b"x", None));
    }
    // The command line makes missing folders too.
    let op = VaultOp::Create {
        path: "new/dir\u{4}/a.md".into(),
        content: None,
        template: None,
    };
    refused("cli", execute_op(&root, &op, &TemplateCfg::default()));
    assert_eq!(paths(&root), before);
    assert_eq!(read_file_at(&root, "twice.md").unwrap(), "my text");
}

#[test]
fn an_import_makes_no_such_name() {
    let (_guard, root) = common::build_vault();
    let ctx = Arc::new(ImportContext::new());
    let writer = BridgeWriter::new(
        root.clone(),
        ctx,
        Box::new(|_, job| job()),
        Box::new(|| true),
    );
    let before = paths(&root);
    assert!(writer.create_folder("a\u{4}b").is_err());
    for bad in ["a\u{4}b.md", "new\u{4}/a.md"] {
        assert!(writer.write_file(bad, b"x", FileTimes::default()).is_err());
    }
    assert_eq!(paths(&root), before);
}

/// Windows cannot hold these files at all.
#[cfg(unix)]
mod on_disk_already {
    use super::*;
    use jasper_lib::folder_import::{import_path, ExecOp, DEFAULT_IMPORT_LIMITS};
    use jasper_lib::metadata::MetadataCache;
    use jasper_lib::{delete_at, read_tree, stat_at, write_file_at};

    #[test]
    fn a_file_that_has_such_a_name_can_be_used_renamed_and_deleted() {
        let (_guard, root) = common::build_vault();
        fs::create_dir(root.join("Dir\u{4}")).unwrap();
        for rel in [
            "\u{4} twice.md",
            "Icon\r",
            "Dir\u{4}/a.md",
            "Dir\u{4}/Icon\r",
        ] {
            fs::write(root.join(rel), "old").unwrap();
            assert_eq!(read_file_at(&root, rel).unwrap(), "old", "{rel:?}");
            write_file_at(&root, rel, "new", None).unwrap();
            assert_eq!(read_file_at(&root, rel).unwrap(), "new", "{rel:?}");
            stat_at(&root, rel).unwrap();
        }
        let listed = read_tree(&root).unwrap();
        assert!(listed.iter().any(|n| n.rel_path == "\u{4} twice.md"));
        let mut cache = MetadataCache::default();
        cache.index_path(&root, "\u{4} twice.md").unwrap();
        cache.index_path(&root, "Dir\u{4}/a.md").unwrap();

        // Its folder still takes new notes, and moving it is not naming it.
        create_note_at(&root, "Dir\u{4}/fresh.md", "x", None).unwrap();
        create_attachment_at(&root, "Dir\u{4}/pic.png", b"x", None).unwrap();
        create_folder_at(&root, "Other").unwrap();
        rename_at(&root, "\u{4} twice.md", "Other/\u{4} twice.md").unwrap();

        rename_at(&root, "Other/\u{4} twice.md", "twice.md").unwrap();
        assert_eq!(read_file_at(&root, "twice.md").unwrap(), "new");
        rename_at(&root, "Dir\u{4}", "Dir").unwrap();
        delete_at(&root, "Dir/Icon\r", "trash").unwrap();
        delete_at(&root, "Icon\r", "permanent").unwrap();
        assert!(!root.join("Icon\r").exists() && !root.join("Dir/Icon\r").exists());
    }

    #[test]
    fn a_dropped_folder_is_imported_without_such_files() {
        let (_guard, root) = common::build_vault();
        let from = tempfile::tempdir().unwrap();
        let src = from.path().join("Project");
        fs::create_dir_all(src.join("sub\u{4}")).unwrap();
        for rel in ["a.md", "Icon\r", "b\u{4}.md", "sub\u{4}/c.md"] {
            fs::write(src.join(rel), "x").unwrap();
        }
        let mut exec = |op: ExecOp| op.apply(&root);
        let report = import_path(&root, &src, "", &DEFAULT_IMPORT_LIMITS, &mut exec).unwrap();
        assert_eq!(report.written, ["Project/a.md"]);
        assert_eq!(report.skipped.len(), 3, "{:?}", report.skipped);
        assert!(report.skipped.iter().all(|s| s.reason == "invalid_name"));
    }
}
