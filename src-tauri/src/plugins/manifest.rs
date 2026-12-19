use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::config::VAULT_CONFIG_DIR;

/// Subdirectory (under `.jasper/`) that holds one folder per installed
/// plugin, each containing `manifest.json` (+ eventually `main.js`,
/// `styles.css`, `data.json` — all follow-on).
pub const PLUGINS_SUBDIR: &str = "plugins";
/// Filename inside each plugin folder (Obsidian's `$D` constant, see
/// EH-0014 bite 1 evidence).
pub const MANIFEST_FILE: &str = "manifest.json";
/// A manifest is a small hand-authored JSON file; anything past this is
/// almost certainly not a real manifest and is rejected rather than parsed,
/// bounding memory use for a hostile/corrupt `.jasper/plugins/` tree.
pub const MAX_MANIFEST_SIZE: u64 = 256 * 1024; // 256 KB
/// Upper bound on plugins returned by [`scan_plugins`]. Obsidian-scale is
/// dozens; this is generous. Bounds syscalls + retained manifest structs for a
/// hostile `.jasper/plugins/` tree with hundreds of thousands of subfolders.
pub const MAX_SCANNED_PLUGINS: usize = 512;

/// Declarative permissions inside `manifest.json`'s optional `"jasper"` block.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JasperManifestPermissions {
    /// Allowed HTTP(S) hosts (`example.com` or `example.com:8443`).
    pub net: Vec<String>,
    /// Allowed executable basenames (e.g. `git`).
    pub exec: Vec<String>,
    /// Allowed filesystem scopes (`vault`, `pick-read`, `pick-write`).
    pub fs: Vec<String>,
}

impl JasperManifestPermissions {
    pub fn is_empty(&self) -> bool {
        self.net.is_empty() && self.exec.is_empty() && self.fs.is_empty()
    }
}

/// Optional `"jasper"` metadata block on a plugin's `manifest.json`.
/// Plain Obsidian manifests omit it and deserialize with `jasper: None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct JasperManifestMeta {
    pub api_version: String,
    /// `"webview"` (default) or `"worker"` (isolated Web Worker realm).
    pub runtime: String,
    pub permissions: JasperManifestPermissions,
}

/// One discovered plugin's manifest. Field names match Obsidian's
/// `PluginManifest` (TODO.md §11 collapsed appendix) via `camelCase` rename.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    // Obsidian only requires `id` and `name`; the rest are optional there, so
    // hand-authored minimal plugins must load here too.
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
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
    /// Optional Jasper-native API/runtime/permissions declaration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jasper: Option<JasperManifestMeta>,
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

/// Reject a structurally-valid `PluginManifest` whose required string fields
/// (`id`, `name`, matching Obsidian) are blank. `serde` already rejects a
/// payload missing either key; this catches "present but blank". The id is
/// further validated as a safe folder name wherever it becomes a path.
pub fn validate_manifest(m: &PluginManifest) -> Result<(), PluginManifestError> {
    if m.id.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("id"));
    }
    if m.name.trim().is_empty() {
        return Err(PluginManifestError::InvalidField("name"));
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
        // The entry's OWN file type: unlike `Path::is_dir()` it does not follow
        // links. A plugin folder has to be a real directory inside the vault —
        // a symlink (Windows: junction) planted in a synced vault would
        // otherwise point the loader at a directory the vault does not contain.
        // (`DirEntry::file_type` reports both symlinks and junctions as links.)
        let is_real_dir = entry.file_type().map(|ft| ft.is_dir()).unwrap_or(false);
        if !is_real_dir {
            continue;
        }
        let manifest_path = dir.join(MANIFEST_FILE);
        match load_manifest(&manifest_path) {
            // SECURITY: trust is pinned by id against `.jasper/plugins/<id>/main.js`,
            // but the loader evaluates `main.js` from this scanned `dir`. A synced
            // vault could plant `evil/` claiming an already-trusted id and have it
            // load under that id's consent. Only accept a folder named exactly its id.
            Ok(manifest) if dir.file_name() != Some(std::ffi::OsStr::new(&manifest.id)) => {
                eprintln!(
                    "[plugins] skipping {}: folder name does not match manifest id {:?}",
                    dir.display(),
                    manifest.id
                );
            }
            Ok(manifest) => out.push(DiscoveredPlugin { manifest, dir }),
            Err(e) => {
                eprintln!("[plugins] skipping {}: {e}", dir.display());
            }
        }
    }
    out.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    out
}
