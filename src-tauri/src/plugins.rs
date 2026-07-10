//! Plugin discovery & manifest validation (EH-0003 / TODO.md §11).
//!
//! Scope of THIS module: scan `<vaultRoot>/.jasper/plugins/*/manifest.json`
//! and validate each manifest against the Obsidian-compatible shape
//! (`{id,name,version,author,description,minAppVersion,isDesktopOnly}`, see
//! EH-0014 card notes bite 1). The eval loader (reading `main.js`, the
//! constrained `require()` shim, instantiation, and the `list_plugins`
//! Tauri command that exposes this scan to the frontend) are explicit
//! follow-on bites — kept out of this file per the EH-0003 card description.
//!
//! A malformed manifest (missing/empty required field, oversized file,
//! invalid JSON) is skipped with a stderr warning rather than aborting the
//! whole scan — mirrors [`crate::vault_config`]'s "corrupt per-vault JSON
//! never bricks vault open" posture. `.jasper/plugins/` itself is untrusted
//! vault content (a synced folder can carry anything), so [`load_manifest`]
//! caps the file read the same way [`crate::fsio::read_file_at`] does.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// Subdirectory (under `.jasper/`) that holds one folder per installed
/// plugin, each containing `manifest.json` (+ eventually `main.js`,
/// `styles.css`, `data.json` — all follow-on).
const PLUGINS_SUBDIR: &str = "plugins";
/// Filename inside each plugin folder (Obsidian's `$D` constant, see
/// EH-0014 bite 1 evidence).
const MANIFEST_FILE: &str = "manifest.json";
/// A manifest is a small hand-authored JSON file; anything past this is
/// almost certainly not a real manifest and is rejected rather than parsed,
/// bounding memory use for a hostile/corrupt `.jasper/plugins/` tree.
const MAX_MANIFEST_SIZE: u64 = 256 * 1024; // 256 KB
/// Enable-state files (`community-plugins.json` / `core-plugins.json`) are a
/// flat id array / id->bool map — a few KB even for a huge install. Cap the
/// read the same way [`load_manifest`] caps the manifest, so a hostile synced
/// vault can't OOM the process by syncing a multi-GB enable-state file.
const MAX_ENABLE_STATE_SIZE: u64 = 256 * 1024; // 256 KB
/// Upper bound on plugins returned by [`scan_plugins`]. Obsidian-scale is
/// dozens; this is generous. Bounds syscalls + retained manifest structs for a
/// hostile `.jasper/plugins/` tree with hundreds of thousands of subfolders.
const MAX_SCANNED_PLUGINS: usize = 512;

/// Read a small untrusted `.jasper/*.json` file with a size cap. Returns
/// `None` (read as "empty/absent") on missing file, oversize, or IO error —
/// the caller's "corrupt per-vault JSON never bricks vault open" posture.
fn read_capped(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_ENABLE_STATE_SIZE {
        eprintln!(
            "[plugins] skipping {} ({} bytes, max {MAX_ENABLE_STATE_SIZE})",
            path.display(),
            meta.len()
        );
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// One discovered plugin's manifest. Field names match Obsidian's
/// `PluginManifest` (TODO.md §11 collapsed appendix) via `camelCase` rename.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub min_app_version: String,
    /// Optional in real-world manifests (Obsidian treats it as `false` when
    /// absent), so it gets a default rather than making the whole manifest
    /// invalid when omitted.
    #[serde(default)]
    pub is_desktop_only: bool,
    /// Absolute path to the plugin's install directory
    /// (`<vaultRoot>/.jasper/plugins/<id>`). NOT part of the on-disk
    /// `manifest.json` shape — populated by [`list_plugins`] from
    /// [`DiscoveredPlugin::dir`] so the frontend (`plugin_loader.js`) can
    /// locate `main.js`/`styles.css` and call `read_plugin_file`. Defaults
    /// to empty when a manifest is read straight from disk by
    /// [`load_manifest`] (which never sets it), so round-tripping a real
    /// manifest.json is unaffected.
    #[serde(default)]
    pub dir: String,
    /// Catch-all for unknown fields. Preserves forward-compat: a newer
    /// Obsidian/Jasper manifest key not in this struct round-trips through
    /// serde instead of being silently dropped on deserialize.
    #[serde(flatten)]
    pub extra: std::collections::HashMap<String, serde_json::Value>,
}

/// A manifest paired with the absolute directory it was discovered in
/// (needed by the follow-on eval loader to locate `main.js`/`data.json`
/// next to it).
#[derive(Debug, Clone)]
pub struct DiscoveredPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
}

/// Why a candidate plugin folder was rejected. Every variant is
/// non-fatal to the overall scan — [`scan_plugins`] logs and skips.
#[derive(Debug, thiserror::Error)]
pub enum PluginManifestError {
    #[error("io error: {0}")]
    Io(String),
    #[error("json error: {0}")]
    Json(String),
    #[error("manifest.json too large ({0} bytes, max {MAX_MANIFEST_SIZE})")]
    TooLarge(u64),
    #[error("missing or empty required field: {0}")]
    InvalidField(&'static str),
}

impl From<std::io::Error> for PluginManifestError {
    fn from(e: std::io::Error) -> Self {
        PluginManifestError::Io(e.to_string())
    }
}
impl From<serde_json::Error> for PluginManifestError {
    fn from(e: serde_json::Error) -> Self {
        PluginManifestError::Json(e.to_string())
    }
}

/// `<vault>/.jasper/plugins`. `root` must already be canonical.
pub fn plugins_dir(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join(PLUGINS_SUBDIR)
}

/// Read, parse, and validate one `manifest.json`. Rejects a file over
/// [`MAX_MANIFEST_SIZE`], invalid JSON, or any required field that is
/// missing/empty. `isDesktopOnly` has no emptiness check (it's a bool).
pub fn load_manifest(manifest_path: &Path) -> Result<PluginManifest, PluginManifestError> {
    let meta = std::fs::metadata(manifest_path)?;
    if meta.len() > MAX_MANIFEST_SIZE {
        return Err(PluginManifestError::TooLarge(meta.len()));
    }
    let raw = std::fs::read_to_string(manifest_path)?;
    let manifest: PluginManifest = serde_json::from_str(&raw)?;
    validate_manifest(&manifest)?;
    Ok(manifest)
}

/// Reject a structurally-valid `PluginManifest` whose required string
/// fields are empty. `serde` already rejects a JSON payload missing one of
/// these keys entirely (no `#[serde(default)]` on them), so this catches
/// the "present but blank" case JSON typing alone can't.
fn validate_manifest(m: &PluginManifest) -> Result<(), PluginManifestError> {
    if m.id.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("id"));
    }
    if m.name.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("name"));
    }
    if m.version.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("version"));
    }
    if m.author.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("author"));
    }
    if m.description.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("description"));
    }
    if m.min_app_version.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("minAppVersion"));
    }
    Ok(())
}

/// Scan `<vaultRoot>/.jasper/plugins/*/manifest.json`, returning one
/// [`DiscoveredPlugin`] per subfolder whose manifest parses and validates.
/// Missing `.jasper/plugins/` yields an empty list (no plugins installed is
/// the common case, not an error). A subfolder with a missing/malformed
/// manifest is skipped with a stderr warning — never aborts the scan.
/// Results are sorted by `id` for stable ordering.
pub fn scan_plugins(root: &Path) -> Vec<DiscoveredPlugin> {
    let base = plugins_dir(root);
    let mut out = Vec::new();
    let entries = match std::fs::read_dir(&base) {
        Ok(entries) => entries,
        Err(_) => return out, // absent/unreadable plugins dir: no plugins.
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_SCANNED_PLUGINS {
            eprintln!(
                "[plugins] plugin scan hit cap ({MAX_SCANNED_PLUGINS}); ignoring remaining subfolders"
            );
            break;
        }
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let manifest_path = dir.join(MANIFEST_FILE);
        match load_manifest(&manifest_path) {
            Ok(manifest) => out.push(DiscoveredPlugin { manifest, dir }),
            Err(e) => {
                eprintln!("[plugins] skipping {}: {e}", dir.display());
            }
        }
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}

// ── Enable-state persistence (EH-0014 bite 1 evidence; TODO.md §11) ────
//
// Two more `.jasper/*.json` files, split-config siblings of
// `vault_config.rs`'s `appearance.json`/`app.json`, but shaped differently
// (Obsidian's community-plugin manager stores an array, its core-plugin
// manager stores an id->bool map — see EH-0014 card notes bite 1), so they
// get their own read/write pair here rather than folding into
// `vault_config::load`/`split_save`.

/// Community plugin enable-state file: `.jasper/community-plugins.json`, a
/// JSON array of enabled plugin ids (Obsidian's `community-plugins.json`
/// shape). Community plugin ids are arbitrary (whatever the user installed
/// into `.jasper/plugins/`), so there is no fixed default set here — an
/// absent/corrupt file just means "nothing enabled".
const COMMUNITY_PLUGINS_STEM: &str = "community-plugins";
/// Core plugin enable-state file: `.jasper/core-plugins.json`, a JSON object
/// mapping plugin id -> enabled bool (Obsidian's `core-plugins.json` shape).
const CORE_PLUGINS_STEM: &str = "core-plugins";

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
    ("graph", true),
    ("note-composer", true),
    ("outgoing-links", true),
    ("outline", true),
    ("page-preview", true),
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

/// Atomically write `.jasper/core-plugins.json` as a JSON id->bool map.
pub fn save_core_plugins(
    root: &Path,
    states: &BTreeMap<String, bool>,
) -> Result<(), SettingsError> {
    let json = serde_json::to_string_pretty(states)?;
    atomic_write_json(&core_plugins_path(root), &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_manifest(dir: &Path, json: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(MANIFEST_FILE), json).unwrap();
    }

    const VALID_JSON: &str = r#"{
        "id": "sample-plugin",
        "name": "Sample Plugin",
        "version": "1.0.0",
        "author": "Jane Dev",
        "description": "Does a thing.",
        "minAppVersion": "0.1.0",
        "isDesktopOnly": true
    }"#;

    #[test]
    fn scan_missing_plugins_dir_yields_empty() {
        let vault = tempfile::tempdir().unwrap();
        let found = scan_plugins(vault.path());
        assert!(found.is_empty());
    }

    #[test]
    fn scan_finds_well_formed_manifest() {
        let vault = tempfile::tempdir().unwrap();
        let plugin_dir = plugins_dir(vault.path()).join("sample-plugin");
        write_manifest(&plugin_dir, VALID_JSON);

        let found = scan_plugins(vault.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "sample-plugin");
        assert_eq!(found[0].manifest.name, "Sample Plugin");
        assert!(found[0].manifest.is_desktop_only);
        assert_eq!(found[0].dir, plugin_dir);
    }

    #[test]
    fn scan_skips_malformed_manifest_without_erroring() {
        let vault = tempfile::tempdir().unwrap();
        // Missing required "author" and "description" fields.
        write_manifest(
            &plugins_dir(vault.path()).join("broken-plugin"),
            r#"{"id":"broken","name":"Broken","version":"1.0.0","minAppVersion":"0.1.0"}"#,
        );
        // A well-formed sibling should still be picked up.
        write_manifest(&plugins_dir(vault.path()).join("sample-plugin"), VALID_JSON);

        let found = scan_plugins(vault.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.id, "sample-plugin");
    }

    #[test]
    fn scan_skips_empty_required_field() {
        let vault = tempfile::tempdir().unwrap();
        write_manifest(
            &plugins_dir(vault.path()).join("blank-id"),
            r#"{"id":"","name":"Blank","version":"1.0.0","author":"A","description":"D","minAppVersion":"0.1.0"}"#,
        );

        let found = scan_plugins(vault.path());
        assert!(found.is_empty());
    }

    #[test]
    fn scan_skips_non_json_manifest() {
        let vault = tempfile::tempdir().unwrap();
        write_manifest(
            &plugins_dir(vault.path()).join("not-json"),
            "not json at all",
        );

        let found = scan_plugins(vault.path());
        assert!(found.is_empty());
    }

    #[test]
    fn load_manifest_rejects_oversized_file() {
        let vault = tempfile::tempdir().unwrap();
        let dir = plugins_dir(vault.path()).join("huge");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(MANIFEST_FILE);
        let oversized = "x".repeat((MAX_MANIFEST_SIZE + 1) as usize);
        std::fs::write(&path, oversized).unwrap();

        let err = load_manifest(&path).unwrap_err();
        assert!(matches!(err, PluginManifestError::TooLarge(_)));
    }

    #[test]
    fn is_desktop_only_defaults_to_false_when_absent() {
        let vault = tempfile::tempdir().unwrap();
        write_manifest(
            &plugins_dir(vault.path()).join("no-desktop-flag"),
            r#"{"id":"p","name":"P","version":"1.0.0","author":"A","description":"D","minAppVersion":"0.1.0"}"#,
        );

        let found = scan_plugins(vault.path());
        assert_eq!(found.len(), 1);
        assert!(!found[0].manifest.is_desktop_only);
    }

    #[test]
    fn manifest_dir_defaults_empty_from_disk_and_round_trips() {
        // The on-disk `manifest.json` never carries a `dir` key — it is
        // populated only by `list_plugins` from `DiscoveredPlugin.dir`.
        // Parsing an on-disk manifest must still succeed with `dir == ""`,
        // and a populated `dir` must round-trip through serde.
        let vault = tempfile::tempdir().unwrap();
        write_manifest(&plugins_dir(vault.path()).join("p"), VALID_JSON);

        let found = scan_plugins(vault.path());
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].manifest.dir, "");

        // Populate dir (as list_plugins does) and round-trip.
        let mut m = found[0].manifest.clone();
        m.dir = found[0].dir.to_string_lossy().into_owned();
        let json = serde_json::to_string(&m).unwrap();
        let back: PluginManifest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn community_plugins_missing_file_reads_empty() {
        let vault = tempfile::tempdir().unwrap();
        assert!(load_community_plugins(vault.path()).is_empty());
    }

    #[test]
    fn enable_state_over_size_cap_reads_empty() {
        // An oversized (hostile/synced) enable-state file must read as empty,
        // not OOM the process. Mirrors load_manifest's size guard.
        let vault = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(vault.path().join(VAULT_CONFIG_DIR)).unwrap();
        let oversized = "x".repeat((MAX_ENABLE_STATE_SIZE + 1) as usize);
        std::fs::write(community_plugins_path(vault.path()), &oversized).unwrap();
        std::fs::write(core_plugins_path(vault.path()), &oversized).unwrap();

        assert!(load_community_plugins(vault.path()).is_empty());
        // core still gets defaults injected, but the oversized file contributes
        // nothing (no non-default entries leaked through).
        let core = load_core_plugins(vault.path());
        assert_eq!(core.len(), CORE_PLUGIN_DEFAULTS.len());
    }

    #[test]
    fn scan_stops_at_plugin_cap() {
        let vault = tempfile::tempdir().unwrap();
        for i in 0..(MAX_SCANNED_PLUGINS + 10) {
            let mut m = VALID_JSON.replace("sample-plugin", &format!("plugin-{i:04}"));
            m = m.replace("Sample Plugin", &format!("Plugin {i}"));
            write_manifest(&plugins_dir(vault.path()).join(format!("p{i:04}")), &m);
        }
        let found = scan_plugins(vault.path());
        assert_eq!(found.len(), MAX_SCANNED_PLUGINS);
    }

    #[test]
    fn community_plugins_round_trip() {
        let vault = tempfile::tempdir().unwrap();
        let ids = vec!["dataview".to_owned(), "templater".to_owned()];
        save_community_plugins(vault.path(), &ids).unwrap();

        let reloaded = load_community_plugins(vault.path());
        assert_eq!(reloaded, ids);
    }

    #[test]
    fn core_plugins_missing_file_injects_all_defaults() {
        let vault = tempfile::tempdir().unwrap();
        let states = load_core_plugins(vault.path());
        for (id, default_on) in CORE_PLUGIN_DEFAULTS {
            assert_eq!(
                states.get(*id),
                Some(default_on),
                "missing default for {id}"
            );
        }
    }

    #[test]
    fn core_plugins_round_trip_injects_defaults_for_missing_keys() {
        let vault = tempfile::tempdir().unwrap();
        // Write a file that only overrides one known id and carries one
        // unknown (forward-compat) id; every other CORE_PLUGIN_DEFAULTS id is
        // absent from the file entirely.
        std::fs::create_dir_all(vault.path().join(".jasper")).unwrap();
        std::fs::write(
            core_plugins_path(vault.path()),
            r#"{"search": false, "future-plugin": true}"#,
        )
        .unwrap();

        let loaded = load_core_plugins(vault.path());
        // Explicit override respected.
        assert_eq!(loaded.get("search"), Some(&false));
        // Unknown forward-compat key passed through.
        assert_eq!(loaded.get("future-plugin"), Some(&true));
        // Every other known id got its shipped default injected.
        for (id, default_on) in CORE_PLUGIN_DEFAULTS {
            if *id == "search" {
                continue;
            }
            assert_eq!(
                loaded.get(*id),
                Some(default_on),
                "missing default for {id}"
            );
        }

        // Write the defaulted map back, then read again: round-trip stable.
        save_core_plugins(vault.path(), &loaded).unwrap();
        let reread = load_core_plugins(vault.path());
        assert_eq!(reread, loaded);
        assert_eq!(reread.get("future-plugin"), Some(&true));
    }
}
