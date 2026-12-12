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
    assert_eq!(cfg["accent_color"], "#c04a27");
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
    assert_eq!(first["accent_color"], "#c04a27");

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

// ── non-object JSON file in appearance.json is treated as empty ──
#[test]
fn load_treats_non_object_file_as_empty() {
    let (_guard, root) = common::build_vault();
    let path = root.join(".jasper").join("appearance.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "[1, 2, 3]").unwrap();

    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["accent_color"], "#c04a27");
}

// ── attachment keys round-trip and route to app.json ──
#[test]
fn attachment_keys_round_trip_through_split_save() {
    let (_guard, root) = common::build_vault();
    let mut merged = Map::new();
    merged.insert("accent_color".into(), json!("#abcdef"));
    merged.insert("attachment_default_location".into(), json!("subfolder"));
    merged.insert("attachment_subfolder_path".into(), json!("media"));
    merged.insert("attachment_file_format".into(), json!("image-${date}.jpg"));

    split_save_vault_config(&root, &merged).expect("split_save");

    let back = load_vault_config(&root).expect("load");
    assert_eq!(back["attachment_default_location"], "subfolder");
    assert_eq!(back["attachment_subfolder_path"], "media");
    assert_eq!(back["attachment_file_format"], "image-${date}.jpg");

    let app_path = root.join(".jasper/appearance.json");
    let app_raw: Value = serde_json::from_str(&std::fs::read_to_string(app_path).unwrap()).unwrap();
    assert!(app_raw.get("attachment_default_location").is_none());

    let main_path = root.join(".jasper/app.json");
    let main_raw: Value =
        serde_json::from_str(&std::fs::read_to_string(main_path).unwrap()).unwrap();
    assert_eq!(main_raw["attachment_default_location"], "subfolder");
}

// ── new_note_template: validated on load (untrusted synced value) ──
#[test]
fn new_note_template_defaults_to_empty() {
    let (_guard, root) = common::build_vault();
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["new_note_template"], "");
}

#[test]
fn new_note_template_accepts_vault_relative_md() {
    let (_guard, root) = common::build_vault();
    for ok in ["Templates/Note.md", "t.MD", "a/b/c Daily.md"] {
        write_config_file(&root, "app", json!({ "new_note_template": ok }));
        let cfg = load_vault_config(&root).expect("load");
        assert_eq!(cfg["new_note_template"], ok, "{ok} should be accepted");
    }
}

#[test]
fn new_note_template_rejects_unsafe_values() {
    let (_guard, root) = common::build_vault();
    let bad: Vec<Value> = vec![
        json!("/etc/passwd.md"),
        json!("../outside.md"),
        json!("Templates/../../x.md"),
        json!("Templates\\x.md"),
        json!("C:/x.md"),
        json!("note.md:ads.md"),
        json!("./x.md"),
        json!("Templates/x.txt"),
        json!("Templates//x.md"),
        json!(42),
        json!(null),
    ];
    for v in bad {
        write_config_file(&root, "app", json!({ "new_note_template": v.clone() }));
        let cfg = load_vault_config(&root).expect("load");
        assert_eq!(cfg["new_note_template"], "", "{v} must be reset");
    }
}

// ── accent_color: only #rgb / #rrggbb survive load (matches the frontend) ──
#[test]
fn load_rejects_eight_digit_accent() {
    let (_guard, root) = common::build_vault();
    write_config_file(&root, "appearance", json!({ "accent_color": "#11223344" }));
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["accent_color"], "#c04a27");

    write_config_file(&root, "appearance", json!({ "accent_color": "#abc" }));
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["accent_color"], "#abc");
}

// ── font_family is an appearance key and migrates out of app.json on save ──
#[test]
fn font_family_routes_to_appearance() {
    let (_guard, root) = common::build_vault();
    // Older builds wrote it to app.json; load still picks it up.
    write_config_file(&root, "app", json!({ "font_family": "Georgia" }));
    let merged = load_vault_config(&root).expect("load");
    assert_eq!(merged["font_family"], "Georgia");

    split_save_vault_config(&root, &merged).expect("split_save");
    let read = |name: &str| -> Value {
        serde_json::from_str(
            &std::fs::read_to_string(root.join(format!(".jasper/{name}.json"))).unwrap(),
        )
        .unwrap()
    };
    assert_eq!(read("appearance")["font_family"], "Georgia");
    assert!(read("app").get("font_family").is_none());
}

// ── validate: bool/enum keys from a hostile synced app.json reset to defaults ──
#[test]
fn hostile_bool_and_enum_values_reset_to_defaults() {
    let (_guard, root) = common::build_vault();
    write_config_file(
        &root,
        "app",
        json!({
            "spellcheck": "yes",
            "confirm_delete": 0,
            "strict_line_breaks": "true",
            "rtl_interface": "<img src=x onerror=alert(1)>",
            "default_view_mode": "\"><script>",
            "default_edit_mode": "vim",
            "properties_display": 7,
            "default_file_mode": "",
            "default_note_location": "../../etc",
            "new_link_format": null,
        }),
    );
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["spellcheck"], true);
    assert_eq!(cfg["confirm_delete"], true);
    assert_eq!(cfg["strict_line_breaks"], false);
    assert_eq!(cfg["rtl_interface"], false);
    assert_eq!(cfg["default_view_mode"], "editing");
    assert_eq!(cfg["default_edit_mode"], "live_preview");
    assert_eq!(cfg["properties_display"], "visible");
    assert_eq!(cfg["default_file_mode"], "last");
    assert_eq!(cfg["default_note_location"], "vault");
    assert_eq!(cfg["new_link_format"], "shortest");
}

#[test]
fn valid_bool_and_enum_values_pass_through() {
    let (_guard, root) = common::build_vault();
    write_config_file(
        &root,
        "app",
        json!({
            "spellcheck": false,
            "rtl_interface": true,
            "default_view_mode": "source",
            "default_edit_mode": "source",
            "properties_display": "hidden",
            "default_file_mode": "new_tab",
            "default_note_location": "specific",
            "new_link_format": "absolute",
        }),
    );
    let cfg = load_vault_config(&root).expect("load");
    assert_eq!(cfg["spellcheck"], false);
    assert_eq!(cfg["rtl_interface"], true);
    assert_eq!(cfg["default_view_mode"], "source");
    assert_eq!(cfg["default_edit_mode"], "source");
    assert_eq!(cfg["properties_display"], "hidden");
    assert_eq!(cfg["default_file_mode"], "new_tab");
    assert_eq!(cfg["default_note_location"], "specific");
    assert_eq!(cfg["new_link_format"], "absolute");
}

#[test]
fn new_note_folder_rejects_traversal_and_keeps_safe_paths() {
    for (input, expected) in [
        (json!("Inbox/Daily"), json!("Inbox/Daily")),
        (json!(""), json!("")),
        (json!("../outside"), json!("")),
        (json!("/abs"), json!("")),
        (json!(42), json!("")),
    ] {
        let (_guard, root) = common::build_vault();
        write_config_file(&root, "app", json!({ "new_note_folder": input.clone() }));
        let cfg = load_vault_config(&root).expect("load");
        assert_eq!(cfg["new_note_folder"], expected, "input {input}");
    }
}

#[test]
fn font_size_rejects_u64_truncation_and_out_of_range_values() {
    for (input, expected) in [
        (json!(8u64), json!(8)),
        (json!(72u64), json!(72)),
        (json!(7u64), json!(16)),
        (json!(73u64), json!(16)),
        (json!(4_294_967_306u64), json!(16)), // (1 << 32) + 10 must not truncate to 10
    ] {
        let (_guard, root) = common::build_vault();
        write_config_file(&root, "appearance", json!({ "font_size": input.clone() }));
        let cfg = load_vault_config(&root).expect("load");
        assert_eq!(cfg["font_size"], expected, "input {input}");
    }
}
