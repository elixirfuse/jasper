// Per-vault workspace split-tree integration tests (EH-0013): on-disk
// persistence, corrupt/wrong-shape fallback, and from_value/to_value
// round-trips, exercised against a real temp vault via the public
// `jasper_lib::workspace::*` surface.
//
// The unit tests in `workspace::tests` cover the pure logic; these add
// end-to-end on-disk coverage using the shared `common::build_vault()` fixture.

mod common;

use jasper_lib::workspace::{
    from_value, load, save, to_value, FloatingWindow, SidebarState, SplitDirection, WorkspaceNode,
    WorkspaceState, WorkspaceTab,
};
use serde_json::json;

fn empty_map() -> serde_json::Map<String, serde_json::Value> {
    serde_json::Map::new()
}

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
                        extra: empty_map(),
                    }],
                    active_tab_id: Some("tab-a".to_owned()),
                    extra: empty_map(),
                },
                WorkspaceNode::Leaf {
                    id: "leaf-b".to_owned(),
                    tabs: vec![WorkspaceTab {
                        id: "tab-b".to_owned(),
                        title: "New tab".to_owned(),
                        tab_type: "empty".to_owned(),
                        path: None,
                        pinned: true,
                        extra: empty_map(),
                    }],
                    active_tab_id: Some("tab-b".to_owned()),
                    extra: empty_map(),
                },
            ],
            sizes: vec![50.0, 50.0],
            extra: empty_map(),
        },
        active_leaf_id: Some("leaf-b".to_owned()),
        left_sidebar: SidebarState {
            collapsed: true,
            extra: empty_map(),
        },
        right_sidebar: SidebarState {
            collapsed: false,
            extra: empty_map(),
        },
        floating_windows: Vec::new(),
        extra: empty_map(),
    }
}

fn one_floating_window() -> FloatingWindow {
    FloatingWindow {
        x: 10.0,
        y: 20.0,
        width: 640.0,
        height: 480.0,
        maximized: false,
        tree: WorkspaceNode::Leaf {
            id: "leaf-float".to_owned(),
            tabs: vec![WorkspaceTab {
                id: "tab-float".to_owned(),
                title: "Floating note".to_owned(),
                tab_type: "md".to_owned(),
                path: Some("Floating.md".to_owned()),
                pinned: false,
                extra: empty_map(),
            }],
            active_tab_id: Some("tab-float".to_owned()),
            extra: empty_map(),
        },
        extra: empty_map(),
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

// ── right sidebar defaults collapsed in default tree ──
#[test]
fn default_tree_right_sidebar_is_collapsed() {
    assert!(WorkspaceState::default_tree().right_sidebar.collapsed);
}

// ── load tolerates missing rightSidebar key and defaults to collapsed ──
#[test]
fn load_tolerates_missing_right_sidebar_key() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("workspace.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"root":{"kind":"leaf","id":"leaf-x","tabs":[],"activeTabId":null},"activeLeafId":"leaf-x","leftSidebar":{"collapsed":true}}"#,
    )
    .unwrap();

    let loaded = load(&root).expect("load");
    assert_eq!(
        loaded.root,
        WorkspaceNode::Leaf {
            id: "leaf-x".to_owned(),
            tabs: Vec::new(),
            active_tab_id: None,
            extra: serde_json::Map::new(),
        }
    );
    assert!(loaded.left_sidebar.collapsed);
    assert!(loaded.right_sidebar.collapsed);
}

// ── floating_windows: missing key on disk defaults to empty (upgrade path) ──
#[test]
fn load_tolerates_missing_floating_windows_key_defaults_empty() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("workspace.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        r#"{"root":{"kind":"leaf","id":"leaf-x","tabs":[],"activeTabId":null},"activeLeafId":"leaf-x"}"#,
    )
    .unwrap();

    let loaded = load(&root).expect("load");
    assert_eq!(loaded.floating_windows, Vec::new());
}

// ── floating_windows: save -> load round-trips a FloatingWindow unchanged ──
#[test]
fn save_then_load_round_trips_a_floating_window() {
    let (_guard, root) = common::build_vault();
    let mut original = two_leaf_split();
    original.floating_windows = vec![one_floating_window()];

    save(&root, &original).expect("save");
    let loaded = load(&root).expect("load");
    assert_eq!(loaded, original);
    assert_eq!(loaded.floating_windows.len(), 1);
}

// Sidebar view placement (sidebar_views.js) rides in SidebarState's flatten
// `extra`; the typed Rust round-trip must not strip it or the user's
// moved-view layout resets on every backend save.
#[test]
fn sidebar_views_placement_survives_round_trip() {
    let mut v = to_value(&two_leaf_split());
    v["leftSidebar"] = json!({"collapsed": false, "views": ["bookmarks", "outline"]});
    v["rightSidebar"] = json!({"collapsed": true, "views": ["tags"]});
    let back = to_value(&from_value(v));
    assert_eq!(
        back["leftSidebar"]["views"],
        json!(["bookmarks", "outline"])
    );
    assert_eq!(back["rightSidebar"]["views"], json!(["tags"]));
    assert_eq!(back["rightSidebar"]["collapsed"], json!(true));
}
