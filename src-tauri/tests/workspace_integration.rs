// Per-vault workspace split-tree integration tests (EH-0013): on-disk
// persistence, corrupt/wrong-shape fallback, and from_value/to_value
// round-trips, exercised against a real temp vault via the public
// `jasper_lib::workspace::*` surface.
//
// The unit tests in `workspace::tests` cover the pure logic; these add
// end-to-end on-disk coverage using the shared `common::build_vault()` fixture.

mod common;

use jasper_lib::workspace::{
    from_value, load, save, to_value, SidebarState, SplitDirection, WorkspaceNode, WorkspaceState,
    WorkspaceTab,
};
use serde_json::json;

fn two_leaf_split() -> WorkspaceState {
    WorkspaceState {
        root: WorkspaceNode::Split {
            id: "split-1".to_owned(),
            direction: SplitDirection::Horizontal,
            children: vec![
                WorkspaceNode::Leaf {
                    id: "leaf-a".to_owned(),
                    tabs: vec![WorkspaceTab {
                        id: "tab-a".to_owned(),
                        title: "Notes".to_owned(),
                        tab_type: "md".to_owned(),
                        path: Some("Notes.md".to_owned()),
                        pinned: false,
                    }],
                    active_tab_id: Some("tab-a".to_owned()),
                },
                WorkspaceNode::Leaf {
                    id: "leaf-b".to_owned(),
                    tabs: vec![WorkspaceTab {
                        id: "tab-b".to_owned(),
                        title: "New tab".to_owned(),
                        tab_type: "empty".to_owned(),
                        path: None,
                        pinned: true,
                    }],
                    active_tab_id: Some("tab-b".to_owned()),
                },
            ],
            sizes: vec![50.0, 50.0],
        },
        active_leaf_id: Some("leaf-b".to_owned()),
        left_sidebar: SidebarState { collapsed: true },
        right_sidebar: SidebarState { collapsed: false },
    }
}

// ── load: a fresh vault with no .jasper/workspace.json yields the default tree ──
#[test]
fn load_on_fresh_vault_yields_default_tree() {
    let (_guard, root) = common::build_vault();
    let ws = load(&root).expect("load");
    assert_eq!(ws, WorkspaceState::default_tree());
}

// ── save: creates .jasper/ when absent ──
#[test]
fn save_creates_jasper_dir_when_absent() {
    let (_guard, root) = common::build_vault();
    save(&root, &WorkspaceState::default_tree()).expect("save");
    assert!(root.join(".jasper").join("workspace.json").exists());
}

// ── save then load round-trips a full split tree (not just the default) ──
#[test]
fn save_then_load_round_trips_a_split_tree() {
    let (_guard, root) = common::build_vault();
    let original = two_leaf_split();
    save(&root, &original).expect("save");
    let loaded = load(&root).expect("load");
    assert_eq!(loaded, original);
}

// ── load: corrupt JSON on disk falls back to the default tree, never panics ──
#[test]
fn load_treats_corrupt_json_as_default() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("workspace.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "{ not valid json ][").unwrap();

    let loaded = load(&root).expect("load must not error on corrupt file");
    assert_eq!(loaded, WorkspaceState::default_tree());
}

// ── load: valid JSON with the wrong shape also falls back to the default tree ──
#[test]
fn load_treats_wrong_shape_as_default() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("workspace.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"foo":"bar"}"#).unwrap();

    let loaded = load(&root).expect("load");
    assert_eq!(loaded, WorkspaceState::default_tree());
}

// ── from_value / to_value: the shape the Tauri commands shuttle to/from JS ──
#[test]
fn from_value_tolerates_frontend_shape() {
    let v = serde_json::to_value(two_leaf_split()).unwrap();
    let parsed = from_value(v);
    assert_eq!(parsed, two_leaf_split());
}

#[test]
fn from_value_falls_back_to_default_on_garbage() {
    let garbage = json!({"totally": "wrong", "shape": [1, 2, 3]});
    assert_eq!(from_value(garbage), WorkspaceState::default_tree());
}

#[test]
fn to_value_round_trips_through_from_value() {
    let state = two_leaf_split();
    let v = to_value(&state);
    let back = from_value(v);
    assert_eq!(back, state);
}

// ── full round-trip: save → external rewrite → load picks up the rewrite ──
// Mirrors the watcher hot-reload path (an external tool edits workspace.json).
#[test]
fn external_edit_is_picked_up_by_reload() {
    let (_guard, root) = common::build_vault();
    save(&root, &WorkspaceState::default_tree()).unwrap();

    let rewritten = two_leaf_split();
    std::fs::write(
        root.join(".jasper").join("workspace.json"),
        serde_json::to_string_pretty(&rewritten).unwrap(),
    )
    .unwrap();

    let reloaded = load(&root).expect("reload");
    assert_eq!(reloaded, rewritten);
}
