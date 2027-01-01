use super::*;
use std::fs;
use tempfile::tempdir;

#[test]
fn reads_text_and_refuses_folders_and_invalid_utf8() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    fs::write(root.join("a.md"), "hello").unwrap();
    fs::write(root.join("bad.md"), [0xff, 0xfe]).unwrap();
    fs::create_dir(root.join("dir")).unwrap();
    assert_eq!(read_file_at(&root, "a.md").unwrap(), "hello");
    assert_eq!(read_file_binary_at(&root, "a.md").unwrap(), b"hello");
    assert!(read_file_at(&root, "bad.md").is_err());
    assert!(matches!(
        read_file_at(&root, "dir"),
        Err(VaultError::InvalidPath(_))
    ));
    assert!(matches!(
        read_file_at(&root, "none.md"),
        Err(VaultError::NotFound)
    ));
}

#[test]
fn refuses_text_over_the_cap() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let f = fs::File::create(root.join("big.md")).unwrap();
    f.set_len(MAX_TEXT_FILE_SIZE + 1).unwrap(); // sparse: no real disk use
    assert!(matches!(
        read_file_at(&root, "big.md"),
        Err(VaultError::Io(_))
    ));
}

/// Opening a FIFO blocks until a writer appears, so a read must refuse it
/// without opening it. Run on a thread so a regression fails instead of hanging.
#[cfg(unix)]
#[test]
fn refuses_a_fifo_without_blocking() {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let status = std::process::Command::new("mkfifo")
        .arg(root.join("pipe.md"))
        .status()
        .unwrap();
    assert!(status.success());
    let (tx, rx) = std::sync::mpsc::channel();
    let r = root.clone();
    std::thread::spawn(move || {
        let _ = tx.send(read_file_at(&r, "pipe.md").is_err());
    });
    let refused = rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("read_file_at blocked on a FIFO");
    assert!(refused);
}

/// Every node's nearest preceding shallower node must be its parent folder,
/// i.e. the flat list is depth-first and children follow their parent.
fn assert_children_follow_parent(nodes: &[FileNode]) {
    let mut stack: Vec<&FileNode> = Vec::new();
    for n in nodes {
        while stack.last().is_some_and(|p| p.depth >= n.depth) {
            stack.pop();
        }
        let want = n.rel_path.rsplit_once('/').map(|(p, _)| p);
        let got = stack.last().map(|p| p.rel_path.as_str());
        assert_eq!(want, got, "{} is not under its parent", n.rel_path);
        if let Some(p) = stack.last() {
            assert_eq!(p.depth + 1, n.depth, "{} depth gap", n.rel_path);
        }
        if n.kind == "folder" {
            stack.push(n);
        }
    }
}

fn sort_fixture() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for d in ["a/inner", "b"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    for f in [
        "a/x.md",
        "a/y.md",
        "a/inner/deep.md",
        "b/z.md",
        "c.md",
        "m.md",
    ] {
        fs::write(root.join(f), "").unwrap();
    }
    (tmp, root)
}

#[test]
fn every_sort_mode_keeps_children_after_their_parent() {
    let (_tmp, root) = sort_fixture();
    for sort in [TreeSort::Alpha, TreeSort::AlphaDesc] {
        let nodes = read_tree_sorted(&root, sort).unwrap();
        assert_eq!(nodes.len(), 9, "{sort:?}");
        assert_children_follow_parent(&nodes);
    }
}

#[test]
fn sort_modes_order_siblings_per_directory() {
    let (_tmp, root) = sort_fixture();
    let paths = |sort| -> Vec<String> {
        read_tree_sorted(&root, sort)
            .unwrap()
            .into_iter()
            .map(|n| n.rel_path)
            .collect()
    };
    assert_eq!(
        paths(TreeSort::Alpha),
        [
            "a",
            "a/inner",
            "a/inner/deep.md",
            "a/x.md",
            "a/y.md",
            "b",
            "b/z.md",
            "c.md",
            "m.md"
        ]
    );
    assert_eq!(
        paths(TreeSort::AlphaDesc),
        [
            "m.md",
            "c.md",
            "b",
            "b/z.md",
            "a",
            "a/y.md",
            "a/x.md",
            "a/inner",
            "a/inner/deep.md"
        ]
    );
    // The default walk is the ascending mode.
    assert_eq!(
        read_tree(&root)
            .unwrap()
            .into_iter()
            .map(|n| n.rel_path)
            .collect::<Vec<_>>(),
        paths(TreeSort::Alpha)
    );
}

#[test]
fn tree_sort_wire_names_match_the_frontend() {
    assert_eq!(
        serde_json::from_str::<TreeSort>("\"alpha\"").unwrap(),
        TreeSort::Alpha
    );
    assert_eq!(
        serde_json::from_str::<TreeSort>("\"alpha-desc\"").unwrap(),
        TreeSort::AlphaDesc
    );
    assert!(serde_json::from_str::<TreeSort>("\"mtime\"").is_err());
}

/// A synced vault can carry a symlink to a folder outside it. The walks list
/// the link itself and never descend through it, and a symlinked vault root
/// is still walked (walkdir's follow_root_links default). Pins walkdir 2's
/// behavior across the walkdir 3 upgrade.
#[cfg(unix)]
#[test]
fn walks_do_not_descend_into_symlinked_folders() {
    let tmp = tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("vault");
    let outside = base.join("outside");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("sub/in.md"), "x").unwrap();
    fs::write(outside.join("secret.md"), "x").unwrap();
    fs::write(outside.join("drawing.canvas"), "{}").unwrap();
    std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

    let tree = read_tree(&root).unwrap();
    let paths: Vec<_> = tree.iter().map(|n| n.rel_path.as_str()).collect();
    assert_eq!(paths, ["link", "sub", "sub/in.md"]);
    let link = tree.iter().find(|n| n.rel_path == "link").unwrap();
    assert_eq!(link.kind, "file");

    assert_eq!(collect_all_files(&root), ["sub/in.md"]);
    assert!(collect_canvas_files(&root).is_empty());

    // A symlinked root is followed, as before.
    let alias = base.join("alias");
    std::os::unix::fs::symlink(&root, &alias).unwrap();
    assert_eq!(collect_all_files(&alias), ["sub/in.md"]);
}

#[test]
fn the_tree_sorts_numbers_as_numbers_and_ignores_case() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["Day 10.md", "Day 2.md", "Zebra.md", "apple.md"] {
        std::fs::write(dir.path().join(name), "").unwrap();
    }
    let names = |sort| {
        let nodes = read_tree_sorted(dir.path(), sort).unwrap();
        nodes.into_iter().map(|n| n.name).collect::<Vec<_>>()
    };
    let mut expected = vec!["apple.md", "Day 2.md", "Day 10.md", "Zebra.md"];
    assert_eq!(names(TreeSort::Alpha), expected);
    expected.reverse();
    assert_eq!(names(TreeSort::AlphaDesc), expected);
}
