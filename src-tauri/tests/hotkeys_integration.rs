// Per-vault hotkeys integration tests (EH-0016): on-disk persistence, load+merge
// (override wins over defaults), and overrides-only save (default bindings are
// NOT written), exercised against a real temp vault via the public
// `jasper_lib::hotkeys::*` surface.
//
// The unit tests in `hotkeys::tests` cover the pure logic; these add end-to-end
// on-disk coverage using the shared `common::build_vault()` fixture.

mod common;

use std::collections::BTreeMap;

use jasper_lib::hotkeys::{default_hotkeys, from_value, load, save, to_value};
use serde_json::{json, Value};

// ── load: a fresh vault with no .jasper/hotkeys.json yields the full defaults ──
#[test]
fn load_on_fresh_vault_yields_defaults() {
    let (_guard, root) = common::build_vault();
    let m = load(&root).expect("load");
    assert_eq!(m, default_hotkeys());
    // Spot-check a couple of commands so a default-shape drift is caught here,
    // not just in the unit test.
    assert_eq!(m.get("open-settings").unwrap(), &vec!["mod+,".to_owned()]);
    assert_eq!(
        m.get("search-in-vault").unwrap(),
        &vec!["mod+shift+f".to_owned()]
    );
}

// ── load: an on-disk override merges over the defaults (override wins) ──
#[test]
fn load_merges_disk_override_over_defaults() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("hotkeys.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, r#"{"close-tab":["mod+q"],"custom-cmd":["f2"]}"#).unwrap();

    let m = load(&root).expect("load");
    // Override applied.
    assert_eq!(m.get("close-tab").unwrap(), &vec!["mod+q".to_owned()]);
    // Brand-new command not in defaults passes through.
    assert_eq!(m.get("custom-cmd").unwrap(), &vec!["f2".to_owned()]);
    // Untouched default survives.
    assert_eq!(m.get("toggle-bold").unwrap(), &vec!["mod+b".to_owned()]);
}

// ── save: writes ONLY overrides; a default binding is omitted from disk ──
#[test]
fn save_writes_overrides_only_and_round_trips() {
    let (_guard, root) = common::build_vault();
    // Effective map = defaults, plus one rebind + one custom.
    let mut effective = default_hotkeys();
    effective.insert("close-tab".to_owned(), vec!["mod+q".to_owned()]);
    effective.insert("custom".to_owned(), vec!["mod+shift+k".to_owned()]);
    save(&root, &effective).expect("save");

    // On disk: only the two non-default bindings.
    let raw = std::fs::read_to_string(root.join(".jasper").join("hotkeys.json")).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    let obj = v.as_object().unwrap();
    assert_eq!(obj.len(), 2, "only overrides written: {raw}");
    assert_eq!(obj["close-tab"], json!(["mod+q"]));
    assert_eq!(obj["custom"], json!(["mod+shift+k"]));
    // A default binding must NOT appear.
    assert!(
        !obj.contains_key("toggle-bold"),
        "default binding leaked to disk: {raw}"
    );

    // Reload merges back → full effective map restored.
    let reloaded = load(&root).expect("reload");
    assert_eq!(
        reloaded.get("close-tab").unwrap(),
        &vec!["mod+q".to_owned()]
    );
    assert_eq!(
        reloaded.get("custom").unwrap(),
        &vec!["mod+shift+k".to_owned()]
    );
    assert_eq!(
        reloaded.get("toggle-bold").unwrap(),
        &vec!["mod+b".to_owned()]
    );
}

// ── save: creates .jasper/ when absent ──
#[test]
fn save_creates_jasper_dir_when_absent() {
    let (_guard, root) = common::build_vault();
    // Remove any .jasper/ the fixture might have created (it doesn't, but be
    // explicit): there is none here.
    save(&root, &default_hotkeys()).expect("save");
    assert!(root.join(".jasper").join("hotkeys.json").exists());
}

// ── from_value / to_value: the shape the Tauri commands shuttle to/from JS ──
#[test]
fn from_value_tolerates_frontend_shape_with_single_strings() {
    let mut obj = serde_json::Map::new();
    obj.insert("a".into(), json!(["mod+a"]));
    obj.insert("b".into(), json!("mod+b")); // single-string shape
    obj.insert("c".into(), json!([])); // explicit empty array → preserved (unbind signal)
    obj.insert("d".into(), json!(42)); // malformed → dropped
    let m: BTreeMap<String, Vec<String>> = from_value(&obj);
    assert_eq!(m.get("a").unwrap(), &vec!["mod+a".to_owned()]);
    assert_eq!(m.get("b").unwrap(), &vec!["mod+b".to_owned()]);
    assert_eq!(m.get("c").unwrap(), &Vec::<String>::new());
    assert!(!m.contains_key("d"));
}

// ── to_value then from_value round-trips an effective map ──
#[test]
fn to_value_round_trips_through_from_value() {
    let mut m = BTreeMap::new();
    m.insert("x".to_owned(), vec!["mod+x".to_owned()]);
    m.insert(
        "y".to_owned(),
        vec!["mod+shift+y".to_owned(), "f4".to_owned()],
    );
    let v = to_value(&m);
    let obj = v.as_object().unwrap();
    let back: BTreeMap<String, Vec<String>> = from_value(obj);
    assert_eq!(back, m);
}

// ── full round-trip: save → external rewrite → load picks up the rewrite ──
// Mirrors the watcher hot-reload path (an external tool edits hotkeys.json).
#[test]
fn external_edit_is_picked_up_by_reload() {
    let (_guard, root) = common::build_vault();
    let mut effective = default_hotkeys();
    effective.insert("close-tab".to_owned(), vec!["mod+q".to_owned()]);
    save(&root, &effective).unwrap();

    // An external tool rewrites the file with a different binding.
    std::fs::write(
        root.join(".jasper").join("hotkeys.json"),
        r#"{"close-tab":["mod+shift+w"]}"#,
    )
    .unwrap();

    let reloaded = load(&root).expect("reload");
    assert_eq!(
        reloaded.get("close-tab").unwrap(),
        &vec!["mod+shift+w".to_owned()]
    );
}

// ── an explicit unbind of a default command survives a vault reopen ──
// Regression test: unbinding a default command must persist as an on-disk
// empty-array override, not be silently dropped and revert to default.
#[test]
fn unbinding_a_default_command_survives_reopen() {
    let (_guard, root) = common::build_vault();
    let mut effective = default_hotkeys();
    effective.insert("toggle-italic".to_owned(), Vec::new());
    save(&root, &effective).expect("save");

    let raw = std::fs::read_to_string(root.join(".jasper").join("hotkeys.json")).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        v["toggle-italic"],
        json!([]),
        "unbind must be written as an explicit empty array: {raw}"
    );

    // Simulate reopening the vault (or a hot-reload): the unbind must not
    // revert to the code default.
    let reopened = load(&root).expect("reopen");
    assert_eq!(
        reopened.get("toggle-italic").unwrap(),
        &Vec::<String>::new()
    );
}
