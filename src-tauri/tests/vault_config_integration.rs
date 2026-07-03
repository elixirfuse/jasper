// Per-vault config integration tests (EH-0015 §2): split-file persistence,
// load+merge (app wins), debounced split-save, and hot-reload (external edit
// re-picked-up by load), exercised against a real on-disk temp vault via the
// public `jasper_lib::vault_config::*` surface.
//
// The unit tests in `vault_config::tests` cover the pure logic; these add
// end-to-end on-disk coverage using the shared `common::build_vault()` fixture.

mod common;

use jasper_lib::{load_vault_config, seed_vault_defaults, split_save_vault_config};
use serde_json::{json, Map, Value};

/// Write a raw JSON object into `<vault>/.jasper/<name>.json`.
fn write_config_file(root: &std::path::Path, name: &str, obj: Value) {
    let path = root.join(".jasper").join(format!("{name}.json"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_string_pretty(&obj).unwrap()).unwrap();
}

// ── load: merge order (app wins) against a real vault ──
#[test]
fn load_merges_app_over_appearance_on_disk() {
    let (_guard, root) = common::build_vault();
    write_config_file(
        &root,
        "appearance",
        json!({ "accent_color": "#111111", "font_size": 12 }),
    );
    write_config_file(
        &root,
        "app",
        json!({ "accent_color": "#222222", "delete_mode": "trash" }),
    );

    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(
        cfg["accent_color"], "#222222",
        "app.json must override appearance.json"
    );
    assert_eq!(cfg["font_size"], 12, "appearance-only key preserved");
    assert_eq!(cfg["delete_mode"], "trash", "app-only key preserved");
}

// ── load: missing files yield injected defaults ──
#[test]
fn load_with_no_jasper_dir_yields_defaults() {
    let (_guard, root) = common::build_vault();
    // No .jasper/ at all.
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["accent_color"], "#7c3aed");
    assert_eq!(cfg["font_size"], 16);
    assert_eq!(cfg["delete_mode"], "system");
}

// ── split_save: routes keys to the right file, atomic on disk ──
#[test]
fn split_save_routes_keys_and_round_trips() {
    let (_guard, root) = common::build_vault();
    let mut merged = Map::new();
    merged.insert("accent_color".into(), json!("#abcdef"));
    merged.insert("font_size".into(), json!(18));
    merged.insert("delete_mode".into(), json!("permanent"));
    merged.insert("spellcheck".into(), json!(true));
    merged.insert("vim_mode".into(), json!(false));

    split_save_vault_config(&root, &merged).expect("split_save");

    // Both files must exist on disk.
    assert!(root.join(".jasper/appearance.json").exists());
    assert!(root.join(".jasper/app.json").exists());

    // And reload yields the same merged object (app wins, defaults injected
    // only for absent keys — none here).
    let back = load_vault_config(&root).expect("reload");
    assert_eq!(back["accent_color"], "#abcdef");
    assert_eq!(back["font_size"], 18);
    assert_eq!(back["delete_mode"], "permanent");
    assert_eq!(back["spellcheck"], true);
    assert_eq!(back["vim_mode"], false);

    // Verify the routing split directly by reading the raw files.
    let appearance_raw: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".jasper/appearance.json")).unwrap(),
    )
    .unwrap();
    let app_raw: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join(".jasper/app.json")).unwrap())
            .unwrap();
    assert!(
        appearance_raw.get("delete_mode").is_none(),
        "delete_mode must not be in appearance"
    );
    assert!(
        app_raw.get("accent_color").is_none(),
        "accent_color must not be in app"
    );
    assert!(app_raw.get("spellcheck").is_some());
}

// ── seed_defaults: one-time, idempotent, lifts legacy ──
#[test]
fn seed_defaults_writes_once_and_lifts_legacy() {
    let (_guard, root) = common::build_vault();
    assert!(!root.join(".jasper/appearance.json").exists());

    let legacy = {
        let mut m = Map::new();
        m.insert("accent_color".into(), json!("#999999"));
        m.insert("font_size".into(), json!(14));
        m
    };
    seed_vault_defaults(&root, Some(&legacy)).expect("seed");
    let first: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".jasper/appearance.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(first["accent_color"], "#999999");
    assert_eq!(first["font_size"], 14);

    // Second seed must NOT overwrite an existing appearance.json.
    seed_vault_defaults(&root, None).expect("seed again");
    let second: Value = serde_json::from_str(
        &std::fs::read_to_string(root.join(".jasper/appearance.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(second["accent_color"], "#999999", "seed must be idempotent");
}

// ── hot-reload: external edit is picked up by load() ──
// load() re-reads from disk every call, so the watcher hot-reload path (which
// calls load) reflects an external edit without a restart.
#[test]
fn external_edit_is_reflected_by_reload() {
    let (_guard, root) = common::build_vault();
    let first = load_vault_config(&root).expect("load");
    assert_eq!(first["accent_color"], "#7c3aed");

    // Simulate an external edit (another tool, or a synced change) to
    // appearance.json.
    write_config_file(
        &root,
        "appearance",
        json!({ "accent_color": "#feed00", "font_size": 21 }),
    );
    let second = load_vault_config(&root).expect("reload");
    assert_eq!(second["accent_color"], "#feed00");
    assert_eq!(second["font_size"], 21);
}

// ── delete-mode default is injected even when app.json is absent ──
#[test]
fn delete_mode_defaults_when_only_appearance_exists() {
    let (_guard, root) = common::build_vault();
    write_config_file(
        &root,
        "appearance",
        json!({ "accent_color": "#000000", "font_size": 10 }),
    );
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["delete_mode"], "system", "delete_mode default injected");
}
