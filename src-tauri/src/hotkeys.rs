//! Per-vault `.jasper/hotkeys.json` — default bindings, load+merge, atomic save.
//!
//! Backs the frontend hotkey registry (EH-0016). The on-disk file holds only
//! *overrides* the user has rebound; defaults live in code ([`DEFAULT_HOTKEYS`])
//! and are merged on load (override wins). This keeps the file small and means
//! a default change in a new release takes effect for everyone who hasn't
//! explicitly rebound that command.
//!
//! ## Chord format
//! Canonical chords are lowercase strings: `"mod+n"`, `"mod+shift+f"`,
//! `"mod+,"`. `mod` resolves to Cmd on macOS / Ctrl elsewhere at the
//! *frontend* match site (the Rust side never parses chords — it only stores
//! and round-trips them). The frontend JS ([`crate`] hotkeys.js) matches
//! modifier tokens case-insensitively, so it doesn't matter that this side's
//! defaults are lowercase while the JS defaults are Title-Case. The terminal
//! key must still be the literal character/name a `KeyboardEvent.key` would
//! report (e.g. `","`, not the word `"comma"`), since the frontend never
//! translates between the two.
//!
//! MUST stay in sync with the frontend `DEFAULT_HOTKEYS` in `src/js/hotkeys.js`
//! so a fresh vault's first merge is a no-op.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// File stem under `.jasper/`.
const HOTKEYS_STEM: &str = "hotkeys";

/// One command id → its list of chord strings. `BTreeMap` for stable ordering
/// on save (smaller diffs, deterministic round-trip). The values are
/// `Vec<String>` to mirror Obsidian, which allows multiple chords per command.
pub type HotkeyMap = BTreeMap<String, Vec<String>>;

/// Default chord for each bindable command id. A fresh vault with no
/// `.jasper/hotkeys.json` resolves to exactly this. Keep the ids in sync with
/// the JS `DEFAULT_HOTKEYS` and the `COMMANDS` entries in `data.js`.
///
/// Order doesn't matter (BTreeMap sorts by key); listed grouped for readability.
pub fn default_hotkeys() -> HotkeyMap {
    let mut m = HotkeyMap::new();
    m.insert("create-new-note".to_owned(), vec!["mod+n".to_owned()]);
    m.insert("open-quick-switcher".to_owned(), vec!["mod+o".to_owned()]);
    m.insert("open-command-palette".to_owned(), vec!["mod+p".to_owned()]);
    m.insert("open-settings".to_owned(), vec!["mod+,".to_owned()]);
    m.insert("toggle-reading-view".to_owned(), vec!["mod+e".to_owned()]);
    m.insert("close-tab".to_owned(), vec!["mod+w".to_owned()]);
    m.insert("search-in-vault".to_owned(), vec!["mod+shift+f".to_owned()]);
    m.insert("toggle-bold".to_owned(), vec!["mod+b".to_owned()]);
    m.insert("toggle-italic".to_owned(), vec!["mod+i".to_owned()]);
    m.insert("split-right".to_owned(), vec![]);
    m.insert("split-down".to_owned(), vec![]);
    m.insert("close-pane".to_owned(), vec!["mod+shift+w".to_owned()]);
    m
}

/// `<vault>/.jasper/hotkeys.json`. `root` must already be canonical.
pub fn hotkeys_path(root: &Path) -> std::path::PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{HOTKEYS_STEM}.json"))
}

/// Read the on-disk override map. Returns an empty map if the file is absent
/// (mirrors the per-vault config read: missing file ≡ no overrides ≡ defaults).
/// A non-object JSON or parse error is treated as empty so a corrupt file can
/// never brick keybindings — the merge then yields the safe defaults.
fn read_overrides(root: &Path) -> Result<HotkeyMap, SettingsError> {
    let path = hotkeys_path(root);
    if !path.exists() {
        return Ok(HotkeyMap::new());
    }
    let raw = std::fs::read_to_string(&path)?;
    let value: Value = serde_json::from_str(&raw)?;
    match value {
        Value::Object(obj) => {
            let mut out = HotkeyMap::new();
            for (k, v) in obj {
                match v {
                    // An array is an explicit override — including an empty
                    // one (or one that filters down to empty), which is the
                    // signal "unbind this command". Insert it as-is so that
                    // signal survives into the merged effective map; only a
                    // wrong-typed value below is treated as malformed/absent.
                    Value::Array(arr) => {
                        let chords: Vec<String> = arr
                            .into_iter()
                            .filter_map(|x| match x {
                                Value::String(s) if !s.is_empty() => Some(s),
                                _ => None,
                            })
                            .collect();
                        out.insert(k, chords);
                    }
                    Value::String(s) if !s.is_empty() => {
                        out.insert(k, vec![s]);
                    }
                    // Malformed (wrong type, or empty string): drop.
                    _ => {}
                }
            }
            Ok(out)
        }
        // Non-object file (array/string/number) → no overrides.
        _ => Ok(HotkeyMap::new()),
    }
}

/// Merge defaults with on-disk overrides (override wins). Returns the full
/// effective map. An unbound command is kept as a *present* entry with an
/// empty chord vec (not removed from the map) — that's what lets an explicit
/// unbind round-trip through [`to_value`]/`get_hotkeys` to the frontend as a
/// real override, rather than being indistinguishable from "never
/// customized" once it's absent from the JSON the frontend merges. Pure: no
/// mutation of `AppState`.
pub fn load(root: &Path) -> Result<HotkeyMap, SettingsError> {
    let mut merged = default_hotkeys();
    let overrides = read_overrides(root)?;
    for (k, v) in overrides {
        merged.insert(k, v);
    }
    Ok(merged)
}

/// Atomic-write the override map to `.jasper/hotkeys.json`. Creates `.jasper/`
/// if absent. Only non-default bindings are written: a command whose effective
/// chords equal its default is dropped from the file so we don't persist noise
/// (and a future default change then takes effect automatically for it).
pub fn save(root: &Path, effective: &HotkeyMap) -> Result<(), SettingsError> {
    let defaults = default_hotkeys();
    let mut overrides = serde_json::Map::new();
    for (k, chords) in effective {
        // Skip commands whose binding equals the default — keep the file lean.
        if let Some(def) = defaults.get(k) {
            if def == chords {
                continue;
            }
        }
        let arr: Vec<Value> = chords.iter().map(|c| Value::String(c.clone())).collect();
        overrides.insert(k.clone(), Value::Array(arr));
    }
    let path = hotkeys_path(root);
    let json = serde_json::to_string_pretty(&Value::Object(overrides))?;
    atomic_write_json(&path, &json)
}

/// Convenience used by the `set_hotkeys` command's deserialization and by tests.
/// Builds a `HotkeyMap` from a `serde_json::Map<String, Value>` of the shape the
/// frontend sends (`{ commandId: [chord, ...] }`), tolerating the single-string
/// shape too. An explicit array (even an empty one, or one that filters down to
/// empty) is preserved as-is — that's the frontend's signal that a command was
/// deliberately unbound. Only a wrong-typed value is malformed and dropped.
pub fn from_value(obj: &serde_json::Map<String, Value>) -> HotkeyMap {
    let mut out = HotkeyMap::new();
    for (k, v) in obj {
        match v {
            Value::Array(arr) => {
                let chords: Vec<String> = arr
                    .iter()
                    .filter_map(|x| match x {
                        Value::String(s) if !s.is_empty() => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                out.insert(k.clone(), chords);
            }
            Value::String(s) if !s.is_empty() => {
                out.insert(k.clone(), vec![s.clone()]);
            }
            _ => {}
        }
    }
    out
}

/// Inverse of [`from_value`]: render the map as the JSON object the frontend
/// expects (`get_hotkeys` command payload). Pure.
pub fn to_value(map: &HotkeyMap) -> Value {
    let mut obj = serde_json::Map::new();
    for (k, chords) in map {
        let arr: Vec<Value> = chords.iter().map(|c| json!(c)).collect();
        obj.insert(k.clone(), Value::Array(arr));
    }
    Value::Object(obj)
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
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
        assert_eq!(m.len(), 12, "default command count changed: {m:?}");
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
}
