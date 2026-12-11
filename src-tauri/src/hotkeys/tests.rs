use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn unique_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let uniq = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "jasper_hk_{tag}_{}_{}_{}",
        std::process::id(),
        uniq,
        n
    ))
}

fn write_raw(root: &Path, json: &str) {
    let path = hotkeys_path(root);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, json).unwrap();
}

#[test]
fn default_hotkeys_has_expected_commands() {
    let m = default_hotkeys();
    assert_eq!(m.get("create-new-note").unwrap(), &vec!["mod+n".to_owned()]);
    assert_eq!(
        m.get("search-in-vault").unwrap(),
        &vec!["mod+shift+f".to_owned()]
    );
    assert_eq!(m.get("open-settings").unwrap(), &vec!["mod+,".to_owned()]);
    // Spot-check count so a new command isn't silently forgotten.
    assert_eq!(m.get("reset-font-size").unwrap(), &vec!["mod+0".to_owned()]);
    assert!(m.contains_key("open-daily-note"));
    assert!(m.contains_key("open-weekly-note"));
    assert!(m.contains_key("open-monthly-note"));
    assert!(m.contains_key("open-quarterly-note"));
    assert!(m.contains_key("open-prev-periodic-note"));
    assert!(m.contains_key("open-next-periodic-note"));
    assert_eq!(m.len(), 21, "default command count changed: {m:?}");
}

#[test]
fn load_missing_file_yields_defaults() {
    let dir = unique_dir("missing");
    std::fs::create_dir_all(&dir).unwrap();
    let m = load(&dir).unwrap();
    assert_eq!(m, default_hotkeys());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn load_merge_override_wins() {
    let dir = unique_dir("merge");
    std::fs::create_dir_all(&dir).unwrap();
    // Rebind "create-new-note" to Cmd+T; add a brand-new command.
    write_raw(
        &dir,
        r#"{"create-new-note":["mod+t"],"my-custom":["mod+shift+k"]}"#,
    );
    let m = load(&dir).unwrap();
    assert_eq!(m.get("create-new-note").unwrap(), &vec!["mod+t".to_owned()]);
    assert_eq!(m.get("my-custom").unwrap(), &vec!["mod+shift+k".to_owned()]);
    // Untouched default survives.
    assert_eq!(m.get("toggle-bold").unwrap(), &vec!["mod+b".to_owned()]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn load_tolerates_single_string_shape() {
    let dir = unique_dir("singlestr");
    std::fs::create_dir_all(&dir).unwrap();
    write_raw(&dir, r#"{"toggle-bold":"mod+b"}"#);
    let m = load(&dir).unwrap();
    assert_eq!(m.get("toggle-bold").unwrap(), &vec!["mod+b".to_owned()]);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn load_treats_non_object_file_as_empty() {
    let dir = unique_dir("nonobj");
    std::fs::create_dir_all(&dir).unwrap();
    write_raw(&dir, r#"[1,2,3]"#);
    let m = load(&dir).unwrap();
    // Non-object → no overrides → all defaults.
    assert_eq!(m, default_hotkeys());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn save_skips_default_bindings_and_round_trips_overrides() {
    let dir = unique_dir("roundtrip");
    std::fs::create_dir_all(&dir).unwrap();
    let mut effective = default_hotkeys();
    // Rebind one, leave the rest at default.
    effective.insert("close-tab".to_owned(), vec!["mod+q".to_owned()]);
    save(&dir, &effective).unwrap();

    // On disk only the override should be present (defaults omitted).
    let raw = std::fs::read_to_string(hotkeys_path(&dir)).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    let obj = v.as_object().unwrap();
    assert_eq!(obj.len(), 1, "only overrides written: {raw}");
    assert_eq!(obj["close-tab"], json!(["mod+q"]));

    // Reload merges back over defaults → full effective map restored.
    let reloaded = load(&dir).unwrap();
    assert_eq!(
        reloaded.get("close-tab").unwrap(),
        &vec!["mod+q".to_owned()]
    );
    assert_eq!(
        reloaded.get("toggle-bold").unwrap(),
        &vec!["mod+b".to_owned()]
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn save_creates_jasper_dir_if_absent() {
    let dir = unique_dir("mkdir");
    std::fs::create_dir_all(&dir).unwrap();
    // No .jasper/ yet.
    save(&dir, &default_hotkeys()).unwrap();
    assert!(hotkeys_path(&dir).exists());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn from_value_drops_malformed_entries_but_preserves_explicit_unbind() {
    let mut obj = serde_json::Map::new();
    obj.insert("good".into(), json!(["mod+x"]));
    obj.insert("bad-num".into(), json!(42));
    obj.insert("explicit-unbind".into(), json!([]));
    obj.insert("bad-mixed".into(), json!(["mod+y", 7, ""]));
    let m = from_value(&obj);
    assert_eq!(m.get("good").unwrap(), &vec!["mod+x".to_owned()]);
    assert!(!m.contains_key("bad-num"));
    // An explicit empty array is preserved (not dropped) — it's the
    // frontend's signal that the command was deliberately unbound.
    assert_eq!(m.get("explicit-unbind").unwrap(), &Vec::<String>::new());
    assert_eq!(m.get("bad-mixed").unwrap(), &vec!["mod+y".to_owned()]);
}

#[test]
fn load_then_save_persists_an_explicit_unbind_across_reload() {
    let dir = unique_dir("unbind");
    std::fs::create_dir_all(&dir).unwrap();
    // Unbind a default command (mirrors setHotkey(id, []) on the frontend).
    let mut effective = default_hotkeys();
    effective.insert("toggle-bold".to_owned(), Vec::new());
    save(&dir, &effective).unwrap();

    // On disk: an explicit empty array, not a dropped/absent key.
    let raw = std::fs::read_to_string(hotkeys_path(&dir)).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(v["toggle-bold"], json!([]));

    // Reload: the unbind survives — it must NOT revert to the default.
    let reloaded = load(&dir).unwrap();
    assert_eq!(reloaded.get("toggle-bold").unwrap(), &Vec::<String>::new());

    // The effective map serialized for the frontend also carries the
    // explicit empty array (not an absent key), so `mergeHotkeys()` on
    // the JS side can tell "unbound" apart from "never customized".
    let json_out = to_value(&reloaded);
    assert_eq!(json_out["toggle-bold"], json!([]));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn to_value_round_trips_through_from_value() {
    let mut m = HotkeyMap::new();
    m.insert("a".to_owned(), vec!["mod+a".to_owned()]);
    m.insert(
        "b".to_owned(),
        vec!["mod+shift+b".to_owned(), "f2".to_owned()],
    );
    let v = to_value(&m);
    let obj = v.as_object().unwrap();
    let back = from_value(obj);
    assert_eq!(back, m);
}

#[test]
fn load_drops_hostile_ids_and_chords() {
    let dir = unique_dir("hostile");
    std::fs::create_dir_all(&dir).unwrap();
    let long_chord = "a".repeat(MAX_CHORD_LEN + 1);
    let long_id = "x".repeat(MAX_COMMAND_ID_LEN + 1);
    let many: Vec<String> = (0..20).map(|i| format!("\"mod+{i}\"")).collect();
    write_raw(
        &dir,
        &format!(
            r#"{{"ok-cmd":["mod+,","mod+\u0007","{long_chord}"],"bad\nid":["mod+q"],"{long_id}":["mod+w"],"many":[{}]}}"#,
            many.join(",")
        ),
    );
    let m = load(&dir).unwrap();
    assert_eq!(m.get("ok-cmd").unwrap(), &vec!["mod+,".to_owned()]);
    assert!(!m.contains_key("bad\nid"));
    assert!(!m.contains_key(&long_id));
    assert_eq!(m.get("many").unwrap().len(), MAX_CHORDS_PER_COMMAND);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn load_caps_override_count() {
    let dir = unique_dir("count");
    std::fs::create_dir_all(&dir).unwrap();
    let entries: Vec<String> = (0..MAX_OVERRIDES + 50)
        .map(|i| format!("\"cmd-{i}\":[\"mod+{i}\"]"))
        .collect();
    write_raw(&dir, &format!("{{{}}}", entries.join(",")));
    let overrides = read_overrides(&dir).unwrap();
    assert_eq!(overrides.len(), MAX_OVERRIDES);
    std::fs::remove_dir_all(&dir).ok();
}
