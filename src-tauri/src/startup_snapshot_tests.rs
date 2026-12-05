use super::*;
use serde_json::json;

fn node(kind: &'static str, name: &str, depth: usize) -> FileNode {
    let rel = if depth == 0 {
        name.to_owned()
    } else {
        format!("Folder/{name}")
    };
    FileNode {
        kind,
        name: name.to_owned(),
        rel_path: rel,
        depth,
    }
}

fn good() -> StartupSnapshot {
    let tree = vec![
        node("folder", "Folder", 0),
        node("file", "inner.md", 1),
        node("file", "Welcome.md", 0),
    ];
    from_parts(&tree, &WorkspaceState::default_tree())
}

fn raw(v: serde_json::Value) -> String {
    serde_json::to_string(&v).unwrap()
}

#[test]
fn from_parts_keeps_only_top_level_and_round_trips() {
    let s = good();
    assert_eq!(s.tree.len(), 2, "depth>0 nodes are not snapshotted");
    let text = serde_json::to_string(&s).unwrap();
    assert_eq!(parse(&text).unwrap(), s);
}

#[test]
fn save_then_load_round_trips_and_delete_removes() {
    let dir = tempfile::tempdir().unwrap();
    save(dir.path(), "abcdef0123456789", &good()).unwrap();
    assert_eq!(load(dir.path(), "abcdef0123456789"), Some(good()));
    delete(dir.path(), "abcdef0123456789");
    assert_eq!(load(dir.path(), "abcdef0123456789"), None);
}

#[test]
fn path_unsafe_vault_ids_are_refused() {
    let dir = Path::new("/tmp/x");
    for id in ["", "../evil", "a/b", "a\\b", "..", "a.b", &"x".repeat(65)] {
        assert!(snapshot_path(dir, id).is_none(), "{id:?}");
    }
    assert!(snapshot_path(dir, "abcdef0123456789").is_some());
}

#[test]
fn rejects_malformed_json_and_unknown_fields() {
    assert!(matches!(
        parse("{not json"),
        Err(SnapshotError::Malformed(_))
    ));
    assert!(matches!(parse("[]"), Err(SnapshotError::Malformed(_))));
    let mut v = serde_json::to_value(good()).unwrap();
    v["extra"] = json!(1);
    assert!(matches!(parse(&raw(v)), Err(SnapshotError::Malformed(_))));
    let mut v = serde_json::to_value(good()).unwrap();
    v["tree"][0]["depth"] = json!(3);
    assert!(matches!(parse(&raw(v)), Err(SnapshotError::Malformed(_))));
    // Wrong-typed workspace is rejected, not defaulted.
    let mut v = serde_json::to_value(good()).unwrap();
    v["workspace"] = json!({"root": 5});
    assert!(matches!(parse(&raw(v)), Err(SnapshotError::Malformed(_))));
}

#[test]
fn rejects_wrong_version() {
    let mut v = serde_json::to_value(good()).unwrap();
    v["v"] = json!(99);
    assert_eq!(parse(&raw(v)), Err(SnapshotError::Invalid("version")));
}

#[test]
fn rejects_bad_node_shapes() {
    let cases = [
        json!({"kind": "symlink", "name": "a", "rel_path": "a"}),
        json!({"kind": "file", "name": "", "rel_path": ""}),
        json!({"kind": "file", "name": "..", "rel_path": ".."}),
        json!({"kind": "file", "name": "a/b", "rel_path": "a/b"}),
        json!({"kind": "file", "name": "a", "rel_path": "../a"}),
        json!({"kind": "file", "name": "a", "rel_path": "/etc/passwd"}),
        json!({"kind": "file", "name": "a\u{0}b", "rel_path": "a\u{0}b"}),
        json!({"kind": "file", "name": "x".repeat(300), "rel_path": "x".repeat(300)}),
    ];
    for bad in cases {
        let mut v = serde_json::to_value(good()).unwrap();
        v["tree"][0] = bad.clone();
        assert!(
            matches!(parse(&raw(v)), Err(SnapshotError::Invalid(_))),
            "accepted {bad}"
        );
    }
}

#[test]
fn rejects_oversize_input_and_counts() {
    let big = format!(
        "{{\"pad\":\"{}\"}}",
        "a".repeat(MAX_SNAPSHOT_BYTES as usize)
    );
    assert_eq!(parse(&big), Err(SnapshotError::TooLarge));

    let mut s = good();
    s.tree = (0..=MAX_TREE_NODES)
        .map(|i| SnapshotNode {
            kind: "file".into(),
            name: format!("n{i}.md"),
            rel_path: format!("n{i}.md"),
        })
        .collect();
    assert_eq!(validate(&s), Err(SnapshotError::Invalid("tree too large")));

    let mut s = good();
    if let WorkspaceNode::Leaf { tabs, .. } = &mut s.workspace.root {
        *tabs = (0..MAX_LAYOUT_NODES)
            .map(|i| crate::workspace::WorkspaceTab {
                id: format!("t{i}"),
                title: "t".into(),
                tab_type: "md".into(),
                ..Default::default()
            })
            .collect();
    }
    assert_eq!(
        validate(&s),
        Err(SnapshotError::Invalid("layout too large"))
    );
    let dir = tempfile::tempdir().unwrap();
    assert!(
        save(dir.path(), "abc", &s).is_err(),
        "invalid snapshot never written"
    );
}

#[test]
fn load_refuses_oversize_file_before_reading() {
    let dir = tempfile::tempdir().unwrap();
    let path = snapshot_path(dir.path(), "abc").unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, vec![b' '; MAX_SNAPSHOT_BYTES as usize + 1]).unwrap();
    assert_eq!(load(dir.path(), "abc"), None);
}
