//! Per-vault `.jasper/` split-file config: load+merge, atomic split-save, seed.
//!
//! Faithful to EH-0015 (Obsidian's Vault class). Per-vault config is stored as
//! multiple JSON files under `<vault>/.jasper/`:
//!   - `appearance.json` — visual keys (`accent_color`, `font_size`, …).
//!   - `app.json`        — everything else (editor prefs, `delete_mode`, …).
//!   - `hotkeys.json`    — keyboard shortcuts (read-only here for now).
//!
//! ## Merge order (app wins)
//! `load` reads `appearance.json` and `app.json`, then merges them as
//! `Object.assign({}, appearance, app)` — i.e. `app.json` keys override
//! `appearance.json` on collision (matches Obsidian's `reloadConfig`, card
//! EH-0015 bite 2). Known keys absent from both files are injected with their
//! defaults so callers always get a complete object.
//!
//! ## Split-save
//! `split_save` partitions the merged map by [`APPEARANCE_KEYS`] and writes the
//! two files back. Both writes are atomic (temp-then-rename via
//! [`atomic_write_json`]) — strictly better than Obsidian's direct
//! truncate-and-overwrite, which is non-atomic per the EH-0015 evidence.
//!
//! ## Atomicity note
//! The two files are written sequentially (appearance then app); a crash
//! between them can leave the pair half-flushed. This matches Obsidian's
//! behavior (its `saveConfig` writes the two files sequentially too) and is
//! acceptable: the merged read on next load self-heals from whichever files
//! survived.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// Keys routed to `appearance.json` on save (the `AC` set analog, card EH-0015
/// bite 2). `delete_mode` and all future editor/app keys go to `app.json`.
pub const APPEARANCE_KEYS: &[&str] = &["accent_color", "font_size"];

/// Default `accent_color` (CSS hex). Mirrors the historical global default.
pub(crate) const DEFAULT_ACCENT: &str = "#7c3aed";
/// Default `font_size` (px).
pub(crate) const DEFAULT_FONT_SIZE: u32 = 16;
/// Default `delete_mode` — route to the OS recycle bin.
pub(crate) const DEFAULT_DELETE_MODE: &str = "system";

// ── Attachment storage defaults (EH-0011 §8) ─────────────
// These back the future binary-media-paste card: the paste flow will read
// `attachment_default_location` to decide where to drop a Pasted image, and
// `attachment_subfolder_path` for the subfolder routing. `attachment_file_format`
// carries a `${date}` placeholder the frontend expands (Obsidian uses the same
// token, e.g. `Pasted image ${date}.png`). All three live in `app.json`
// (NOT `appearance.json`) — they're storage, not visual — so they stay out of
// `APPEARANCE_KEYS` and route through `split_save`'s default app branch.
/// Default attachment root: `"vault"` (vault root), `"current"` (active note's
/// folder), or `"subfolder"` (a single configurable folder across the vault).
pub(crate) const DEFAULT_ATTACHMENT_LOCATION: &str = "vault";
/// Folder used when `attachment_default_location == "subfolder"`. Vault-relative.
pub(crate) const DEFAULT_ATTACHMENT_SUBFOLDER: &str = "attachments";
/// Filename template for new attachments. `${date}` is expanded by the frontend.
pub(crate) const DEFAULT_ATTACHMENT_FORMAT: &str = "Pasted-${date}.png";

/// Config file stems under `.jasper/`.
const APPEARANCE_STEM: &str = "appearance";
const APP_STEM: &str = "app";

/// `<vault>/.jasper/<name>.json`. `root` must already be canonical.
pub fn vault_config_path(root: &Path, name: &str) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join(format!("{name}.json"))
}

/// Read a per-vault config JSON file as an object map. Returns an empty map if
/// the file is absent (mirrors Obsidian's `readJson` ENOENT → null → {}).
/// Non-object JSON or a parse error propagates as a [`SettingsError`].
fn read_object(root: &Path, name: &str) -> Result<Map<String, Value>, SettingsError> {
    let path = vault_config_path(root, name);
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = std::fs::read_to_string(&path)?;
    let value: Value = serde_json::from_str(&raw)?;
    match value {
        Value::Object(map) => Ok(map),
        // A non-object file (array/string/number) is treated as empty so a
        // corrupt appearance.json can never brick vault open.
        _ => Ok(Map::new()),
    }
}

/// Inject defaults for known keys that are still absent after the merge, so
/// callers always receive a complete object. Mirrors Obsidian's "defaults
/// applied at read sites" pattern but consolidates it here for the merged map.
///
/// `pub` so callers that need a defaulted map without going through `load`
/// (e.g. `open_vault_root`'s error fallback, or `seed_defaults`) can reuse the
/// single source of truth for what the defaults are, instead of hand-rolling
/// a second copy.
pub fn inject_defaults(map: &mut Map<String, Value>) {
    map.entry("accent_color")
        .or_insert_with(|| Value::String(DEFAULT_ACCENT.to_owned()));
    map.entry("font_size")
        .or_insert_with(|| Value::Number(DEFAULT_FONT_SIZE.into()));
    map.entry("delete_mode")
        .or_insert_with(|| Value::String(DEFAULT_DELETE_MODE.to_owned()));
    map.entry("attachment_default_location")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_LOCATION.to_owned()));
    map.entry("attachment_subfolder_path")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_SUBFOLDER.to_owned()));
    map.entry("attachment_file_format")
        .or_insert_with(|| Value::String(DEFAULT_ATTACHMENT_FORMAT.to_owned()));
}

/// Load and merge the per-vault config. Reads `appearance.json` then `app.json`
/// and merges with **app winning** (`Object.assign({}, appearance, app)`),
/// then injects defaults for absent known keys. Missing files contribute `{}`.
///
/// Returns the merged map. Pure: no mutation of `AppState`.
pub fn load(root: &Path) -> Result<Map<String, Value>, SettingsError> {
    let mut merged = read_object(root, APPEARANCE_STEM)?;
    // app wins: extend appearance with app, overwriting on collision.
    let app = read_object(root, APP_STEM)?;
    for (k, v) in app {
        merged.insert(k, v);
    }
    inject_defaults(&mut merged);
    Ok(merged)
}

/// Partition the merged map and write `appearance.json` + `app.json`
/// atomically. Creates `.jasper/` if absent. See module docs for the
/// sequential-write atomicity caveat.
pub fn split_save(root: &Path, merged: &Map<String, Value>) -> Result<(), SettingsError> {
    let mut appearance = Map::new();
    let mut app = Map::new();
    for (k, v) in merged {
        if APPEARANCE_KEYS.contains(&k.as_str()) {
            appearance.insert(k.clone(), v.clone());
        } else {
            app.insert(k.clone(), v.clone());
        }
    }
    write_object(root, APPEARANCE_STEM, &appearance)?;
    write_object(root, APP_STEM, &app)?;
    Ok(())
}

/// Pretty-print an object map and atomic-write it (temp-then-rename).
fn write_object(root: &Path, name: &str, map: &Map<String, Value>) -> Result<(), SettingsError> {
    let path = vault_config_path(root, name);
    let json = serde_json::to_string_pretty(map)?;
    atomic_write_json(&path, &json)
}

/// Seed `.jasper/appearance.json` with defaults the first time a vault is
/// opened (so the file exists and is writable from the start). If it already
/// exists this is a no-op. The optional `legacy` map (lifted from a pre-card
/// global `jasper.json`) overrides the hardcoded defaults on a one-time
/// upgrade, preserving an existing user's look.
pub fn seed_defaults(
    root: &Path,
    legacy: Option<&Map<String, Value>>,
) -> Result<(), SettingsError> {
    let path = vault_config_path(root, APPEARANCE_STEM);
    if path.exists() {
        return Ok(());
    }
    // Start from the single source of truth for defaults (`inject_defaults`)
    // rather than a second, hand-maintained copy of the accent/font values —
    // a future default added there would otherwise silently stay missing from
    // the on-disk seed file.
    let mut defaults = Map::new();
    inject_defaults(&mut defaults);
    let mut appearance = Map::new();
    for key in APPEARANCE_KEYS {
        if let Some(v) = defaults.get(*key) {
            appearance.insert((*key).to_owned(), v.clone());
        }
    }
    // One-time upgrade lift: keep the user's pre-card global look.
    if let Some(leg) = legacy {
        for key in APPEARANCE_KEYS {
            if let Some(v) = leg.get(*key).cloned() {
                appearance.insert((*key).to_owned(), v);
            }
        }
    }
    write_object(root, APPEARANCE_STEM, &appearance)
}

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    // Unique temp dir; caller removes it. Keeps the suite parallel-safe.
    fn unique_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "jasper_vc_{tag}_{}_{}_{}",
            std::process::id(),
            uniq,
            n
        ))
    }

    fn write_raw(root: &Path, name: &str, json: &str) {
        let path = vault_config_path(root, name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json).unwrap();
    }

    #[test]
    fn load_missing_files_yield_defaults() {
        let dir = unique_dir("missing");
        std::fs::create_dir_all(&dir).unwrap();
        let cfg = load(&dir).unwrap();
        assert_eq!(cfg["accent_color"], DEFAULT_ACCENT);
        assert_eq!(cfg["font_size"], DEFAULT_FONT_SIZE);
        assert_eq!(cfg["delete_mode"], DEFAULT_DELETE_MODE);
        assert_eq!(
            cfg["attachment_default_location"],
            DEFAULT_ATTACHMENT_LOCATION
        );
        assert_eq!(
            cfg["attachment_subfolder_path"],
            DEFAULT_ATTACHMENT_SUBFOLDER
        );
        assert_eq!(cfg["attachment_file_format"], DEFAULT_ATTACHMENT_FORMAT);
        std::fs::remove_dir_all(&dir).ok();
    }

    // ── Attachment config (EH-0011 §8) ───────────────────────
    // The three attachment keys must survive a save→load round-trip AND route
    // to `app.json` (not `appearance.json`) — they're storage config, not
    // visual, so `APPEARANCE_KEYS` deliberately excludes them. If they were
    // ever added to `APPEARANCE_KEYS` by mistake, `split_save` would write
    // them to `appearance.json` and the assertions below would catch it.
    #[test]
    fn attachment_keys_round_trip_through_split_save() {
        let dir = unique_dir("attach_roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let mut merged = Map::new();
        merged.insert("accent_color".into(), Value::String("#abcdef".into()));
        merged.insert(
            "attachment_default_location".into(),
            Value::String("subfolder".into()),
        );
        merged.insert(
            "attachment_subfolder_path".into(),
            Value::String("media".into()),
        );
        merged.insert(
            "attachment_file_format".into(),
            Value::String("image-${date}.jpg".into()),
        );
        split_save(&dir, &merged).unwrap();

        let back = load(&dir).unwrap();
        assert_eq!(back["attachment_default_location"], "subfolder");
        assert_eq!(back["attachment_subfolder_path"], "media");
        assert_eq!(back["attachment_file_format"], "image-${date}.jpg");
        // The appearance file must NOT carry attachment keys (they're app-side).
        let appearance = read_object(&dir, "appearance").unwrap();
        assert!(
            !appearance.contains_key("attachment_default_location"),
            "attachment keys must route to app.json, not appearance.json"
        );
        let app = read_object(&dir, "app").unwrap();
        assert_eq!(app["attachment_default_location"], "subfolder");
        assert_eq!(app["attachment_subfolder_path"], "media");
        assert_eq!(app["attachment_file_format"], "image-${date}.jpg");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_merges_with_app_winning() {
        let dir = unique_dir("merge");
        std::fs::create_dir_all(&dir).unwrap();
        // Both define accent_color; app must win.
        write_raw(
            &dir,
            "appearance",
            "{\"accent_color\":\"#aaaaaa\",\"font_size\":20}",
        );
        write_raw(
            &dir,
            "app",
            "{\"accent_color\":\"#bbbbbb\",\"delete_mode\":\"trash\"}",
        );
        let cfg = load(&dir).unwrap();
        assert_eq!(cfg["accent_color"], "#bbbbbb", "app must win");
        assert_eq!(cfg["font_size"], 20, "appearance-only key preserved");
        assert_eq!(cfg["delete_mode"], "trash", "app-only key preserved");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_treats_non_object_file_as_empty() {
        let dir = unique_dir("nonobj");
        std::fs::create_dir_all(&dir).unwrap();
        write_raw(&dir, "appearance", r#"[1,2,3]"#);
        let cfg = load(&dir).unwrap();
        // Non-object appearance.json → {} → all defaults.
        assert_eq!(cfg["accent_color"], DEFAULT_ACCENT);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn split_save_routes_appearance_keys_to_appearance_json() {
        let dir = unique_dir("split");
        std::fs::create_dir_all(&dir).unwrap();
        let mut merged = Map::new();
        merged.insert("accent_color".into(), Value::String("#abcdef".into()));
        merged.insert("font_size".into(), Value::Number(18.into()));
        merged.insert("delete_mode".into(), Value::String("permanent".into()));
        merged.insert("spellcheck".into(), Value::Bool(true));
        split_save(&dir, &merged).unwrap();

        let app = read_object(&dir, "app").unwrap();
        let appearance = read_object(&dir, "appearance").unwrap();
        assert_eq!(appearance.len(), 2);
        assert_eq!(appearance["accent_color"], "#abcdef");
        assert_eq!(appearance["font_size"], 18);
        assert!(!appearance.contains_key("delete_mode"));
        assert_eq!(app.len(), 2);
        assert_eq!(app["delete_mode"], "permanent");
        assert_eq!(app["spellcheck"], true);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn split_save_creates_jasper_dir_if_absent() {
        let dir = unique_dir("mkdir");
        std::fs::create_dir_all(&dir).unwrap();
        let mut merged = Map::new();
        merged.insert("accent_color".into(), Value::String("#000000".into()));
        split_save(&dir, &merged).unwrap();
        assert!(vault_config_path(&dir, "appearance").exists());
        assert!(vault_config_path(&dir, "app").exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = unique_dir("roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let mut merged = Map::new();
        merged.insert("accent_color".into(), Value::String("#112233".into()));
        merged.insert("font_size".into(), Value::Number(22.into()));
        merged.insert("delete_mode".into(), Value::String("trash".into()));
        merged.insert("line_numbers".into(), Value::Bool(true));
        split_save(&dir, &merged).unwrap();

        let back = load(&dir).unwrap();
        assert_eq!(back["accent_color"], "#112233");
        assert_eq!(back["font_size"], 22);
        assert_eq!(back["delete_mode"], "trash");
        assert_eq!(back["line_numbers"], true);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn seed_defaults_is_idempotent_and_writes_once() {
        let dir = unique_dir("seed");
        std::fs::create_dir_all(&dir).unwrap();
        seed_defaults(&dir, None).unwrap();
        assert!(vault_config_path(&dir, "appearance").exists());
        // Second call must NOT overwrite (idempotent).
        write_raw(&dir, "appearance", "{\"accent_color\":\"#ffffff\"}");
        seed_defaults(&dir, None).unwrap();
        let app = read_object(&dir, "appearance").unwrap();
        assert_eq!(app["accent_color"], "#ffffff", "seed must not clobber");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn seed_defaults_lifts_legacy_global_values() {
        let dir = unique_dir("seedlegacy");
        std::fs::create_dir_all(&dir).unwrap();
        let mut legacy = Map::new();
        legacy.insert("accent_color".into(), Value::String("#999999".into()));
        legacy.insert("font_size".into(), Value::Number(14.into()));
        seed_defaults(&dir, Some(&legacy)).unwrap();
        let app = read_object(&dir, "appearance").unwrap();
        assert_eq!(app["accent_color"], "#999999");
        assert_eq!(app["font_size"], 14);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn external_edit_is_picked_up_by_reload() {
        // load() re-reads from disk every call, so an external edit (the
        // watcher hot-reload path) is reflected without restart.
        let dir = unique_dir("reload");
        std::fs::create_dir_all(&dir).unwrap();
        let first = load(&dir).unwrap();
        assert_eq!(first["accent_color"], DEFAULT_ACCENT);

        // Simulate an external edit to appearance.json.
        write_raw(&dir, "appearance", "{\"accent_color\":\"#feed00\"}");
        let second = load(&dir).unwrap();
        assert_eq!(second["accent_color"], "#feed00");
        std::fs::remove_dir_all(&dir).ok();
    }
}
