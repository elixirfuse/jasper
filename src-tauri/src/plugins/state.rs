use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// Enable-state files (`community-plugins.json` / `core-plugins.json`) are a
/// flat id array / id->bool map — a few KB even for a huge install. Cap the
/// read the same way [`load_manifest`] caps the manifest, so a hostile synced
/// vault can't OOM the process by syncing a multi-GB enable-state file.
pub const MAX_ENABLE_STATE_SIZE: u64 = 256 * 1024; // 256 KB

/// Community plugin enable-state file: `.jasper/community-plugins.json`, a
/// JSON array of enabled plugin ids (Obsidian's `community-plugins.json`
/// shape). Community plugin ids are arbitrary (whatever the user installed
/// into `.jasper/plugins/`), so there is no fixed default set here — an
/// absent/corrupt file just means "nothing enabled".
pub const COMMUNITY_PLUGINS_STEM: &str = "community-plugins";
/// Core plugin enable-state file: `.jasper/core-plugins.json`, a JSON object
/// mapping plugin id -> enabled bool (Obsidian's `core-plugins.json` shape).
pub const CORE_PLUGINS_STEM: &str = "core-plugins";

/// Read a small untrusted `.jasper/*.json` file with a size cap and
/// regular-file check. Returns `None` (read as "empty/absent") on missing file,
/// non-regular file (FIFO/device), oversize, or IO error — the caller's
/// "corrupt per-vault JSON never bricks vault open" posture.
pub fn read_capped(path: &Path) -> Option<String> {
    let read = jasper_core::vault_io::read_regular_string_capped(
        path,
        MAX_ENABLE_STATE_SIZE,
        "enable state",
    );
    crate::config::note_load(
        path,
        matches!(read, Ok(_) | Err(crate::VaultError::NotFound)),
    );
    match read {
        Ok(s) => Some(s),
        Err(crate::VaultError::NotFound) => None,
        Err(e) => {
            eprintln!("[plugins] skipping {}: {e}", path.display());
            None
        }
    }
}

/// Off-by-default core plugins that expand network or active-content surface;
/// they also require per-device opt-in in `GlobalConfig.trusted_core_plugins`
/// so a synced `.jasper/core-plugins.json` cannot silently enable them.
pub const DEVICE_LOCAL_CORE_PLUGINS: &[&str] = &["web-viewer", "publish", "genui"];

/// Jasper's built-in ("core") plugin ids and their shipped-enabled default,
/// mirroring the cosmetic list in `src/js/settings_panels/core_plugins.js`
/// (kebab-cased display names) so the persisted default state matches what
/// the settings panel already shows a first-run user. This is the "hardcoded
/// set" TODO.md §11 bullet 1 calls for; the eval loader that actually runs
/// these is a separate follow-on bite.
pub const CORE_PLUGIN_DEFAULTS: &[(&str, bool)] = &[
    ("audio-recorder", false),
    ("backlinks", true),
    ("bases", true),
    ("bookmarks", true),
    ("canvas", true),
    ("command-palette", true),
    ("daily-notes", true),
    ("file-recovery", true),
    ("files", true),
    ("footnotes-view", false),
    ("format-converter", false),
    // ```openui note blocks (crate::genui). Off: agent-written UI blocks are opt-in.
    ("genui", false),
    ("graph", true),
    ("note-composer", true),
    ("outgoing-links", true),
    ("outline", true),
    ("page-preview", true),
    ("periodic-notes", true),
    ("properties-view", false),
    ("publish", false),
    ("quick-switcher", true),
    ("random-note", false),
    ("search", true),
    ("slash-commands", false),
    ("slides", false),
    ("sync", true),
    ("tags-view", true),
    ("templates", true),
    ("unique-note-creator", false),
    ("web-viewer", false),
    ("word-count", true),
    ("workspaces", false),
];

/// `<vault>/.jasper/community-plugins.json`. `root` must already be canonical.
pub fn community_plugins_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{COMMUNITY_PLUGINS_STEM}.json"))
}

/// `<vault>/.jasper/core-plugins.json`. `root` must already be canonical.
pub fn core_plugins_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{CORE_PLUGINS_STEM}.json"))
}

/// Read `.jasper/community-plugins.json`: a JSON array of enabled plugin
/// ids. A missing file, non-array JSON, or parse error all read as empty
/// (no enabled community plugins) rather than erroring — matches
/// `vault_config::read_object`'s "corrupt per-vault JSON never bricks vault
/// open" posture.
pub fn load_community_plugins(root: &Path) -> Vec<String> {
    let raw = match read_capped(&community_plugins_path(root)) {
        Some(raw) => raw,
        None => return Vec::new(),
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Array(items)) => items
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

/// Atomically write `.jasper/community-plugins.json` as a JSON array of ids.
pub fn save_community_plugins(root: &Path, ids: &[String]) -> Result<(), SettingsError> {
    let json = serde_json::to_string_pretty(ids)?;
    atomic_write_json(&community_plugins_path(root), &json)
}

/// Read `.jasper/core-plugins.json`: a JSON object mapping plugin id ->
/// enabled bool. A missing file, non-object JSON, or parse error all read as
/// empty before defaults are injected. Any [`CORE_PLUGIN_DEFAULTS`] id absent
/// from the file is filled in with its shipped default (mirrors
/// `vault_config::inject_defaults`), so callers always get a complete map
/// even from a brand-new or partially-written file. Unknown ids already
/// present in the file (e.g. from a newer Jasper version) pass through
/// unmodified.
pub fn load_core_plugins(root: &Path) -> BTreeMap<String, bool> {
    let mut states: BTreeMap<String, bool> = match read_capped(&core_plugins_path(root)) {
        Some(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => map
                .into_iter()
                .filter_map(|(k, v)| v.as_bool().map(|b| (k, b)))
                .collect(),
            _ => BTreeMap::new(),
        },
        None => BTreeMap::new(),
    };
    for (id, default_on) in CORE_PLUGIN_DEFAULTS {
        states.entry((*id).to_owned()).or_insert(*default_on);
    }
    states
}

/// Change `.jasper/core-plugins.json`: load, apply `f`, save, under `lock`
/// (`VaultSession::core_plugins_lock`). The Obsidian import merges toggles
/// into the file on the blocking pool while the settings panel can replace
/// it from the main thread; unlocked, a replace that landed between the
/// import's load and its save was dropped.
pub fn update_core_plugins(
    root: &Path,
    lock: &std::sync::Mutex<()>,
    f: impl FnOnce(&mut BTreeMap<String, bool>),
) -> Result<(), SettingsError> {
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut states = load_core_plugins(root);
    f(&mut states);
    save_core_plugins(root, &states)
}

/// Atomically write `.jasper/core-plugins.json` as a JSON id->bool map.
pub fn save_core_plugins(
    root: &Path,
    states: &BTreeMap<String, bool>,
) -> Result<(), SettingsError> {
    let json = serde_json::to_string_pretty(states)?;
    atomic_write_json(&core_plugins_path(root), &json)
}
