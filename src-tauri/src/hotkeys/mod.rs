//! Per-vault `.jasper/hotkeys.json` — default bindings, load+merge, atomic save.
//!
//! Backs the frontend hotkey registry (EH-0016). The on-disk file holds only
//! *overrides* the user has rebound; defaults live in code ([`default_hotkeys`])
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
    // Editor font size (font_size, 8..=72). Terminal keys are the literal
    // `KeyboardEvent.key` values; the image lightbox swallows +/-/0 only
    // while it is open (capture-phase listener), so these don't collide.
    m.insert("increase-font-size".to_owned(), vec!["mod+=".to_owned()]);
    m.insert("decrease-font-size".to_owned(), vec!["mod+-".to_owned()]);
    m.insert("reset-font-size".to_owned(), vec!["mod+0".to_owned()]);
    // Periodic notes (unbound by default; bindable in Hotkeys settings).
    m.insert("open-daily-note".to_owned(), vec![]);
    m.insert("open-weekly-note".to_owned(), vec![]);
    m.insert("open-monthly-note".to_owned(), vec![]);
    m.insert("open-quarterly-note".to_owned(), vec![]);
    m.insert("open-prev-periodic-note".to_owned(), vec![]);
    m.insert("open-next-periodic-note".to_owned(), vec![]);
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
// Bounds for untrusted (synced) hotkeys.json content. Generous for real use
// (the longest default chord is ~20 chars); they exist so a hostile file can't
// push oversized or control-char strings into the UI or the settings panel.
pub(crate) const MAX_COMMAND_ID_LEN: usize = 128;
pub(crate) const MAX_CHORD_LEN: usize = 64;
pub(crate) const MAX_CHORDS_PER_COMMAND: usize = 8;
pub(crate) const MAX_OVERRIDES: usize = 2048;

/// Non-empty, within `max` chars, no control characters. Chord punctuation
/// (`,` `[` `=` …) stays allowed; the frontend escapes on render.
fn is_sane_str(s: &str, max: usize) -> bool {
    !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

fn read_overrides(root: &Path) -> Result<HotkeyMap, SettingsError> {
    let path = hotkeys_path(root);
    if !path.exists() {
        return Ok(HotkeyMap::new());
    }
    let raw = crate::config::read_capped_json(&path)?;
    let value: Value = serde_json::from_str(&raw)?;
    match value {
        Value::Object(obj) => {
            let mut out = HotkeyMap::new();
            for (k, v) in obj {
                if out.len() >= MAX_OVERRIDES {
                    break;
                }
                if !is_sane_str(&k, MAX_COMMAND_ID_LEN) {
                    continue;
                }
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
                                Value::String(s) if is_sane_str(&s, MAX_CHORD_LEN) => Some(s),
                                _ => None,
                            })
                            .take(MAX_CHORDS_PER_COMMAND)
                            .collect();
                        out.insert(k, chords);
                    }
                    Value::String(s) if is_sane_str(&s, MAX_CHORD_LEN) => {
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

#[cfg(test)]
mod tests;
