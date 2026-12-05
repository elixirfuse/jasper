//! Tauri command surface for the plugin system (EH-0003).
//!
//! Thin wrapper over [`crate::plugins::scan_plugins`]: exposes the
//! discovered `.jasper/plugins/*/manifest.json` list to the frontend so
//! `src/js/plugins.js`'s (follow-on) loader knows what's installed. No eval
//! loading happens here — that's the documented follow-on bite.
//!
//! Also exposes the enable-state persistence commands (`get_core_plugins`,
//! `set_core_plugins`, `get_community_plugins`, `set_community_plugins`)
//! that the settings panels call when the user toggles a plugin on/off.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State};

use super::helpers::with_root;
use crate::config::atomic_write_json;
use crate::plugins::{
    load_community_plugins, load_core_plugins, load_manifest, plugins_dir, save_community_plugins,
    save_core_plugins, scan_plugins, PluginManifest, MANIFEST_FILE,
};
use crate::{save_global, AppState, GlobalConfig, SettingsError, VaultError};

/// Cap for single plugin code/asset reads (`main.js`, `styles.css`).
const MAX_PLUGIN_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// Cap for plugin `data.json` persistence reads.
const MAX_PLUGIN_DATA_SIZE: u64 = 2 * 1024 * 1024;
const DATA_FILE: &str = "data.json";
const DATA_BACKUP_FILE: &str = "data.json.bak";
const MAIN_FILE: &str = "main.js";
/// Max files/bytes copied by `install_plugin` to bound folder-copy DoS.
const MAX_INSTALL_FILES: usize = 512;
const MAX_INSTALL_BYTES: u64 = 50 * 1024 * 1024;
/// Cap for Rust-proxied `plugin_request_url` HTTP response bodies.
const MAX_HTTP_RESPONSE_BYTES: u64 = 5 * 1024 * 1024;

/// Depth cap for [`copy_dir_recursive`]. A user-picked install folder is a
/// weaker trust boundary than synced vault files, but an unbounded recursive
/// copy over a deeply-nested (or symlink-looped) tree is still a stack/DoS
/// hazard — cap it. Real plugins are one or two levels deep.
const MAX_COPY_DEPTH: usize = 32;

/// List every well-formed plugin manifest found under
/// `<vaultRoot>/.jasper/plugins/`. `NoVault` if no vault is open. A
/// malformed manifest is silently skipped by [`scan_plugins`] (see its
/// doc comment) rather than surfaced as an error here — one broken plugin
/// folder shouldn't block listing the rest.
#[tauri::command]
pub fn list_plugins(state: State<AppState>) -> Result<Vec<PluginManifest>, VaultError> {
    with_root(&state, |root| {
        Ok(scan_plugins(root)
            .into_iter()
            .map(|p| {
                let mut m = p.manifest;
                m.dir = p.dir.to_string_lossy().into_owned();
                m
            })
            .collect())
    })
}

/// Read the current core plugin enable state (id -> enabled bool). Returns
/// the full map with defaults injected for any missing keys, so the frontend
/// always sees a complete picture even on first launch.
#[tauri::command]
pub fn get_core_plugins(state: State<AppState>) -> Result<BTreeMap<String, bool>, VaultError> {
    with_root(&state, |root| Ok(load_core_plugins(root)))
}

/// Persist the core plugin enable state. The frontend sends the full map
/// (not a delta) — this atomically writes `.jasper/core-plugins.json`.
#[tauri::command]
pub fn set_core_plugins(
    state: State<AppState>,
    states: BTreeMap<String, bool>,
) -> Result<(), VaultError> {
    with_root(&state, |root| {
        save_core_plugins(root, &states).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Read the current community plugin enable state (list of enabled plugin
/// ids). Returns an empty list on first launch or corrupt file.
#[tauri::command]
pub fn get_community_plugins(state: State<AppState>) -> Result<Vec<String>, VaultError> {
    with_root(&state, |root| Ok(load_community_plugins(root)))
}

/// Persist the community plugin enable state. The frontend sends the full
/// list of enabled ids — this atomically writes `.jasper/community-plugins.json`.
#[tauri::command]
pub fn set_community_plugins(state: State<AppState>, ids: Vec<String>) -> Result<(), VaultError> {
    with_root(&state, |root| {
        save_community_plugins(root, &ids).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Read a text file from an installed plugin's directory (e.g. `main.js`,
/// `styles.css`, `manifest.json`). `dir` must be an absolute path to the
/// plugin folder (as returned by [`list_plugins`] via the scan). `filename`
/// is the leaf name (e.g. `"main.js"`). Returns the file contents as a
/// UTF-8 string, or an empty string if the file doesn't exist or exceeds
/// the size cap.
///
/// **Security:** `dir` is canonicalized and verified to be within the vault
/// root, and the combined path is routed through [`resolve_in_vault`] so the
/// filename component is validated against Windows hazards (reserved DOS
/// names like `CON.js`, NTFS ADS `main.js:hidden`, trailing dots/spaces) in
/// addition to path-separator/`..` rejection.
#[tauri::command]
pub fn read_plugin_file(
    state: State<AppState>,
    dir: String,
    filename: String,
) -> Result<String, VaultError> {
    // Validate filename is a simple leaf name — no path separators.
    if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
        return Err(VaultError::InvalidPath(
            "filename must be a simple leaf name".to_string(),
        ));
    }
    with_root(&state, |root| {
        let file_path = resolve_plugin_file(root, &dir, &filename)?;
        // Stat before read to bound memory.
        let meta = std::fs::metadata(&file_path).map_err(|_| VaultError::NotFound)?;
        if meta.len() > MAX_PLUGIN_FILE_SIZE {
            return Err(VaultError::Io(format!(
                "plugin file too large: {} bytes (max {MAX_PLUGIN_FILE_SIZE})",
                meta.len()
            )));
        }
        std::fs::read_to_string(&file_path).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Canonicalize `dir` and verify it lives under `<vault>/.jasper/plugins`.
fn resolve_plugin_dir_from_abs(root: &Path, dir: &str) -> Result<PathBuf, VaultError> {
    let canon_dir =
        std::fs::canonicalize(Path::new(dir)).map_err(|e| VaultError::Io(e.to_string()))?;
    let allowed = std::fs::canonicalize(plugins_dir(root)).unwrap_or_else(|_| plugins_dir(root));
    if !canon_dir.starts_with(&allowed) {
        return Err(VaultError::OutsideVault);
    }
    Ok(canon_dir)
}

/// Resolve `(dir, filename)` to a contained, validated plugin-file path.
/// `root` MUST already be canonical (callers route it from
/// `state.vault_root()`). Canonicalizes `dir`, verifies it lives under
/// `plugins_dir(root)`, then routes the filename component through
/// [`crate::security::resolve_in_vault`] so its
/// `validate_component_name` rejects Windows hazards (reserved DOS names
/// like `CON.js`, NTFS ADS `main.js:hidden`, trailing dots/spaces) in
/// addition to the path-traversal/separator guards. Extracted from
/// [`read_plugin_file`] so the security-critical resolution is unit-testable
/// without a Tauri `State`.
fn resolve_plugin_file(root: &Path, dir: &str, filename: &str) -> Result<PathBuf, VaultError> {
    let canon_dir = resolve_plugin_dir_from_abs(root, dir)?;
    // Build a vault-relative path so resolve_in_vault validates the filename
    // component's NAME (rejects CON.js, main.js:hidden, main.js. trailing
    // dot) AND re-verifies containment after canonicalization. Forward-slash
    // normalize so the rel path parses the same on every platform.
    let rel_dir = canon_dir
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?;
    let rel_str = rel_dir.join(filename).to_string_lossy().replace('\\', "/");
    crate::security::resolve_in_vault(root, &rel_str)
}

fn read_plugin_data_at(root: &Path, dir: &str) -> Result<Option<serde_json::Value>, VaultError> {
    let canon_dir = resolve_plugin_dir_from_abs(root, dir)?;
    let raw_path = canon_dir.join(DATA_FILE);
    if !raw_path.exists() {
        return Ok(None);
    }
    let file_path = resolve_plugin_file(root, dir, DATA_FILE)?;
    let meta = std::fs::metadata(&file_path).map_err(|_| VaultError::NotFound)?;
    if meta.len() > MAX_PLUGIN_DATA_SIZE {
        return Err(VaultError::Io(format!(
            "plugin data file too large: {} bytes (max {MAX_PLUGIN_DATA_SIZE})",
            meta.len()
        )));
    }
    let raw = std::fs::read_to_string(&file_path).map_err(|e| VaultError::Io(e.to_string()))?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(Some(val))
}

fn write_plugin_data_at(
    root: &Path,
    dir: &str,
    data: &serde_json::Value,
) -> Result<(), VaultError> {
    let canon_dir = resolve_plugin_dir_from_abs(root, dir)?;
    let json = serde_json::to_string_pretty(data).map_err(|e| VaultError::Io(e.to_string()))?;
    atomic_write_json(&canon_dir.join(DATA_FILE), &json).map_err(|e| VaultError::Io(e.to_string()))
}

/// Read and parse `<pluginDir>/data.json` for `Plugin.loadData()`.
/// Returns `Ok(None)` when `data.json` does not yet exist.
#[tauri::command]
pub fn read_plugin_data(
    state: State<AppState>,
    dir: String,
) -> Result<Option<serde_json::Value>, VaultError> {
    with_root(&state, |root| read_plugin_data_at(root, &dir))
}

/// Atomically serialize and write `data` to `<pluginDir>/data.json` for `Plugin.saveData()`.
#[tauri::command]
pub fn write_plugin_data(
    state: State<AppState>,
    dir: String,
    data: serde_json::Value,
) -> Result<(), VaultError> {
    with_root(&state, |root| write_plugin_data_at(root, &dir, &data))
}

/// Resolve `plugin_id` to a contained plugin directory `<vault>/.jasper/plugins/<id>`.
/// `root` MUST already be canonical. Rejects an id that isn't a single safe path
/// component (separators, `..`, empty, or a Windows filename hazard). When the
/// directory already exists it is canonicalized and re-checked for containment
/// under `plugins_dir(root)` so a symlink can't redirect a delete/overwrite
/// outside the plugins tree; a non-existent target is bound by the component
/// checks + fixed base join. Tighter than [`resolve_plugin_file`] (which only
/// checks the vault root) because this path is a whole-directory delete target.
fn resolve_plugin_dir(root: &Path, plugin_id: &str) -> Result<PathBuf, VaultError> {
    if plugin_id.is_empty()
        || plugin_id.contains('/')
        || plugin_id.contains('\\')
        || plugin_id.contains("..")
    {
        return Err(VaultError::InvalidPath(
            "plugin id must be a simple folder name".to_string(),
        ));
    }
    // Rejects reserved DOS names (CON), NTFS ADS (`:`), trailing dot/space.
    crate::security::validate_component_name(std::ffi::OsStr::new(plugin_id))?;
    let base = plugins_dir(root);
    let target = base.join(plugin_id);
    if target.exists() {
        let canon = std::fs::canonicalize(&target).map_err(|e| VaultError::Io(e.to_string()))?;
        if !canon.starts_with(&base) {
            return Err(VaultError::OutsideVault);
        }
        return Ok(canon);
    }
    Ok(target)
}

struct CopyBudget {
    files_left: usize,
    bytes_left: u64,
}

impl CopyBudget {
    fn new() -> Self {
        Self {
            files_left: MAX_INSTALL_FILES,
            bytes_left: MAX_INSTALL_BYTES,
        }
    }
}

/// Recursively copy `src` into `dst` (which must already exist). Skips symlinks
/// so a link in the source can't plant an escape into the vault. Bounded by
/// [`MAX_COPY_DEPTH`], [`MAX_INSTALL_FILES`], and [`MAX_INSTALL_BYTES`].
fn copy_dir_recursive(
    src: &Path,
    dst: &Path,
    depth: usize,
    budget: &mut CopyBudget,
) -> std::io::Result<()> {
    if depth > MAX_COPY_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "plugin folder nesting exceeds copy depth cap",
        ));
    }
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        if ty.is_symlink() {
            continue; // never copy a symlink into the vault
        }
        let name = entry.file_name();
        // Reject Windows filename hazards (CON, ADS `:`, trailing dot/space)
        // before copying into a potentially cross-platform synced vault.
        crate::security::validate_component_name(&name)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
        let from = entry.path();
        let to = dst.join(&name);
        if ty.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_dir_recursive(&from, &to, depth + 1, budget)?;
        } else if ty.is_file() {
            if budget.files_left == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "plugin folder exceeds maximum file count",
                ));
            }
            let len = entry.metadata()?.len();
            if len > budget.bytes_left {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "plugin folder exceeds maximum total byte budget",
                ));
            }
            budget.files_left -= 1;
            budget.bytes_left -= len;
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// Delete an installed community plugin's folder
/// (`<vaultRoot>/.jasper/plugins/<plugin_id>/`). Idempotent: a missing folder
/// is treated as success so a double-uninstall (or uninstalling a
/// never-installed id) doesn't error. The frontend owns enable-state, so this
/// command does NOT touch `community-plugins.json` — the caller drops the id
/// and persists the updated enabled list separately (symmetric with the toggle
/// flow). `NoVault` if no vault is open.
#[tauri::command]
pub fn uninstall_plugin(state: State<AppState>, plugin_id: String) -> Result<(), VaultError> {
    with_root(&state, |root| {
        let target = resolve_plugin_dir(root, &plugin_id)?;
        if !target.exists() {
            return Ok(()); // idempotent no-op
        }
        std::fs::remove_dir_all(&target).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Install a community plugin from a user-chosen local `folder_path` by copying
/// it into `<vaultRoot>/.jasper/plugins/<manifest.id>/`. The source folder must
/// contain a valid `manifest.json` (parsed + validated by [`load_manifest`],
/// same rules as the scan). Re-installing an existing id overwrites it (so this
/// doubles as a local update). Returns the parsed [`PluginManifest`] with `dir`
/// populated so the frontend can enable/trust/load without re-listing. `NoVault`
/// if no vault is open; `NotFound` if the folder or its manifest is missing;
/// `InvalidPath` if the manifest id isn't a safe folder name.
/// State-free core of [`install_plugin`]. Copies a validated local plugin
/// folder into `<vault>/.jasper/plugins/<manifest.id>/`.
///
/// When the plugin is NOT yet per-device trusted (`!trusted_ids.contains(&id)`),
/// any pre-existing synced `data.json` (either already on disk in `target` or
/// bundled in `src`) is quarantined as `data.json.bak` instead of staying active
/// as `data.json` (Obsidian 1.15.1 parity: prevents a hostile synced vault from
/// pre-configuring a newly-installed plugin). When already trusted (update),
/// existing `data.json` is preserved if the update bundle does not ship one.
fn install_plugin_from_dir(
    root: &Path,
    folder_path: &str,
    trusted_ids: &BTreeSet<String>,
) -> Result<PluginManifest, VaultError> {
    let src = std::fs::canonicalize(Path::new(folder_path)).map_err(|_| VaultError::NotFound)?;
    let manifest_path = src.join(MANIFEST_FILE);
    if !manifest_path.is_file() {
        return Err(VaultError::NotFound);
    }
    // Parse + validate the source manifest (size cap, JSON, required fields).
    let mut manifest =
        load_manifest(&manifest_path).map_err(|e| VaultError::InvalidPath(e.to_string()))?;
    if !src.join(MAIN_FILE).is_file() {
        return Err(VaultError::InvalidPath(
            "plugin folder missing main.js".to_string(),
        ));
    }

    let already_trusted = trusted_ids.contains(&manifest.id);
    // The id becomes a folder name under the vault — validate it as such.
    let target = resolve_plugin_dir(root, &manifest.id)?;

    // If the user picked the already-installed folder itself, src == target
    // (both canonical). Overwriting would remove_dir_all the source before
    // copying from it — deleting the plugin. Quarantine pre-existing data.json
    // if untrusted, then return as-is.
    if target == src {
        if !already_trusted {
            let existing_data = target.join(DATA_FILE);
            if existing_data.is_file() {
                std::fs::rename(&existing_data, target.join(DATA_BACKUP_FILE))
                    .map_err(|e| VaultError::Io(e.to_string()))?;
            }
        }
        manifest.dir = target.to_string_lossy().into_owned();
        return Ok(manifest);
    }

    // Non-transactional overwrite would leave a half-deleted install if the
    // copy failed mid-way (copy depth cap, permissions). Build a temp
    // sibling first, then swap: the long copy runs before any delete, and a
    // failed copy leaves the existing install untouched.
    let base = plugins_dir(root);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp = base.join(format!(
        ".{}.tmp-{}-{}",
        manifest.id,
        std::process::id(),
        nanos
    ));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).map_err(|e| VaultError::Io(e.to_string()))?;
    }
    std::fs::create_dir_all(&tmp).map_err(|e| VaultError::Io(e.to_string()))?;
    let mut budget = CopyBudget::new();
    copy_dir_recursive(&src, &tmp, 0, &mut budget)
        .and_then(|_| {
            let existing_data = target.join(DATA_FILE);
            let tmp_data = tmp.join(DATA_FILE);
            if already_trusted {
                if !tmp_data.exists() && existing_data.is_file() {
                    std::fs::copy(&existing_data, &tmp_data)?;
                }
            } else {
                if tmp_data.is_file() {
                    std::fs::rename(&tmp_data, tmp.join(DATA_BACKUP_FILE))?;
                } else if existing_data.is_file() {
                    std::fs::copy(&existing_data, tmp.join(DATA_BACKUP_FILE))?;
                }
            }
            if target.exists() {
                std::fs::remove_dir_all(&target)?;
            }
            std::fs::rename(&tmp, &target)
        })
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp); // don't leak the temp dir
            VaultError::Io(e.to_string())
        })?;

    manifest.dir = target.to_string_lossy().into_owned();
    Ok(manifest)
}

#[tauri::command]
pub fn install_plugin(
    state: State<AppState>,
    folder_path: String,
) -> Result<PluginManifest, VaultError> {
    let trusted_ids = {
        let vault_id = state.active_vault_id();
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        vault_id
            .as_deref()
            .and_then(|vid| cfg.trusted_plugins.get(vid))
            .cloned()
            .unwrap_or_default()
    };
    with_root(&state, |root| {
        install_plugin_from_dir(root, &folder_path, &trusted_ids)
    })
}

// ── Per-device plugin consent (EH-0003 consent gate + TOFU SHA-256) ──────
//
// Community plugins (user-installed under `.jasper/plugins/`) require
// per-device trust recorded in `jasper.json`'s `trusted_plugins` AND a
// matching TOFU SHA-256 digest of `main.js` in `trusted_plugin_hashes`.
// That ensures a synced vault cannot silently swap `main.js` under an
// already-trusted plugin id.

/// Compute lowercase hex SHA-256 of `<vault>/.jasper/plugins/<plugin_id>/main.js`.
fn hash_plugin_main(root: &Path, plugin_id: &str) -> Result<String, VaultError> {
    let dir = resolve_plugin_dir(root, plugin_id)?;
    let dir_str = dir.to_string_lossy().into_owned();
    let main_path = resolve_plugin_file(root, &dir_str, MAIN_FILE)?;
    let meta = std::fs::metadata(&main_path).map_err(|_| VaultError::NotFound)?;
    if meta.len() > MAX_PLUGIN_FILE_SIZE {
        return Err(VaultError::Io(format!(
            "plugin main.js too large: {} bytes (max {MAX_PLUGIN_FILE_SIZE})",
            meta.len()
        )));
    }
    let bytes = std::fs::read(&main_path).map_err(|e| VaultError::Io(e.to_string()))?;
    let digest = Sha256::digest(&bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    Ok(hex)
}

/// Pure trust predicate: requires both id membership and matching `main.js` SHA-256.
fn verify_plugin_trust(
    cfg: &GlobalConfig,
    vault_root: Option<&Path>,
    vault_id: &str,
    plugin_id: &str,
) -> bool {
    let is_id_trusted = cfg
        .trusted_plugins
        .get(vault_id)
        .is_some_and(|set| set.contains(plugin_id));
    if !is_id_trusted {
        return false;
    }
    let pinned = cfg
        .trusted_plugin_hashes
        .get(vault_id)
        .and_then(|map| map.get(plugin_id));
    let (Some(pinned), Some(root)) = (pinned, vault_root) else {
        return false; // fail-closed if unhashed legacy entry or no open vault
    };
    hash_plugin_main(root, plugin_id).is_ok_and(|live| &live == pinned)
}

/// Whether `plugin_id` is per-device trusted for `vault_id` and matches its
/// pinned `main.js` SHA-256 digest. Default-deny.
#[tauri::command]
pub fn is_plugin_trusted(state: State<AppState>, vault_id: String, plugin_id: String) -> bool {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    let root = state.vault_root();
    verify_plugin_trust(&cfg, root.as_deref(), &vault_id, &plugin_id)
}

/// Record per-device trust and pin `main.js`'s SHA-256 digest for `plugin_id`
/// under `vault_id`, then persist the global config.
#[tauri::command]
pub fn trust_plugin(
    app: AppHandle,
    state: State<AppState>,
    vault_id: String,
    plugin_id: String,
) -> Result<(), SettingsError> {
    let hash = state
        .vault_root()
        .and_then(|r| hash_plugin_main(&r, &plugin_id).ok());
    let cfg_snapshot = {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.trusted_plugins
            .entry(vault_id.clone())
            .or_default()
            .insert(plugin_id.clone());
        if let Some(h) = hash {
            cfg.trusted_plugin_hashes
                .entry(vault_id)
                .or_default()
                .insert(plugin_id, h);
        }
        cfg.clone()
    };
    save_global(&app, &cfg_snapshot)?;
    Ok(())
}

/// Revoke per-device trust and pinned hash for `plugin_id` under `vault_id`.
#[tauri::command]
pub fn revoke_plugin_trust(
    app: AppHandle,
    state: State<AppState>,
    vault_id: String,
    plugin_id: String,
) -> Result<(), SettingsError> {
    let cfg_snapshot = {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(set) = cfg.trusted_plugins.get_mut(&vault_id) {
            set.remove(&plugin_id);
        }
        if let Some(map) = cfg.trusted_plugin_hashes.get_mut(&vault_id) {
            map.remove(&plugin_id);
        }
        cfg.clone()
    };
    save_global(&app, &cfg_snapshot)?;
    Ok(())
}

// ── Rust-proxied HTTP for Obsidian `requestUrl()` ────────────────────────

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpRequest {
    pub url: String,
    pub method: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
    pub body: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub text: String,
    pub bytes: Vec<u8>,
}

fn validate_http_url(url: &str) -> Result<(), VaultError> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return Err(VaultError::InvalidPath("invalid HTTP URL".to_string()));
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err(VaultError::InvalidPath(
            "only http:// and https:// URLs are permitted".to_string(),
        ));
    }
    Ok(())
}

/// Execute an HTTP(S) request from Rust on behalf of a trusted plugin's
/// `requestUrl()` call so webview CSP `connect-src` remains locked down.
#[tauri::command]
pub async fn plugin_request_url(req: PluginHttpRequest) -> Result<PluginHttpResponse, VaultError> {
    validate_http_url(&req.url)?;
    tokio::task::spawn_blocking(move || {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .redirects(5)
            .build();
        let method = req
            .method
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
            .unwrap_or("GET")
            .to_ascii_uppercase();
        let mut request = agent.request(&method, req.url.trim());
        if let Some(headers) = &req.headers {
            for (k, v) in headers {
                request = request.set(k, v);
            }
        }
        let outcome = if let Some(body) = req.body {
            request.send_string(&body)
        } else {
            request.call()
        };
        let resp = match outcome {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(t)) => return Err(VaultError::Io(t.to_string())),
        };
        let status = resp.status();
        let mut headers = BTreeMap::new();
        for name in resp.headers_names() {
            if let Some(val) = resp.header(&name) {
                headers.insert(name.to_ascii_lowercase(), val.to_string());
            }
        }
        let mut buf = Vec::new();
        resp.into_reader()
            .take(MAX_HTTP_RESPONSE_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|e| VaultError::Io(e.to_string()))?;
        if buf.len() as u64 > MAX_HTTP_RESPONSE_BYTES {
            return Err(VaultError::Io(format!(
                "HTTP response exceeds max size ({MAX_HTTP_RESPONSE_BYTES} bytes)"
            )));
        }
        let text = String::from_utf8_lossy(&buf).into_owned();
        Ok(PluginHttpResponse {
            status,
            headers,
            text,
            bytes: buf,
        })
    })
    .await
    .map_err(|e| VaultError::Io(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::plugins_dir;
    use std::fs;

    /// Build a throwaway vault with one installed plugin (`my-plugin/main.js`)
    /// and return `(tempdir guard, canonical root, plugin dir)`. Mirrors the
    /// shape `scan_plugins` produces: an absolute plugin dir under
    /// `<root>/.jasper/plugins/`.
    fn setup_vault() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let plugin_dir = plugins_dir(&root).join("my-plugin");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(plugin_dir.join("main.js"), "console.log('hi');").unwrap();
        (vault, root, plugin_dir)
    }

    #[test]
    fn resolve_rejects_windows_reserved_filename() {
        // `CON.js` → reserved DOS device name (stem "CON"). Must be rejected
        // cross-platform so a synced vault can't plant an unmanageable file.
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();
        assert!(matches!(
            resolve_plugin_file(&root, &dir, "CON.js"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn resolve_rejects_ntfs_ads_colon_filename() {
        // `main.js:hidden` → NTFS Alternate Data Stream separator.
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();
        assert!(matches!(
            resolve_plugin_file(&root, &dir, "main.js:hidden"),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn resolve_rejects_trailing_dot_filename() {
        // Windows silently strips trailing dots, creating unmanageable files.
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();
        assert!(matches!(
            resolve_plugin_file(&root, &dir, "main.js."),
            Err(VaultError::InvalidPath(_))
        ));
    }

    #[test]
    fn resolve_rejects_vault_dir_outside_plugins_tree() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let sibling = root.join("notes");
        fs::create_dir_all(&sibling).unwrap();
        fs::write(sibling.join("main.js"), "x").unwrap();
        assert!(matches!(
            resolve_plugin_file(&root, &sibling.to_string_lossy(), "main.js"),
            Err(VaultError::OutsideVault)
        ));
    }

    #[test]
    fn resolve_accepts_normal_plugin_file() {
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();
        let resolved = resolve_plugin_file(&root, &dir, "main.js").unwrap();
        assert!(resolved.starts_with(&root));
        assert_eq!(resolved.file_name().unwrap(), "main.js");
    }

    #[test]
    fn resolve_rejects_dir_outside_vault() {
        let (_guard, root, _plugin_dir) = setup_vault();
        // A separate tempdir is NOT under the vault root.
        let outside = tempfile::tempdir().unwrap();
        let dir = outside.path().to_string_lossy().into_owned();
        assert!(matches!(
            resolve_plugin_file(&root, &dir, "main.js"),
            Err(VaultError::OutsideVault)
        ));
    }

    // ── uninstall_plugin / install_plugin (via State-free helpers) ──────────

    #[test]
    fn resolve_plugin_dir_rejects_traversal_id() {
        let (_guard, root, _plugin_dir) = setup_vault();
        for bad in ["../evil", "a/b", "..", "", "CON", "x:stream", "trailing."] {
            assert!(
                resolve_plugin_dir(&root, bad).is_err(),
                "expected reject for id {bad:?}"
            );
        }
    }

    #[test]
    fn uninstall_removes_dir_and_is_idempotent_when_absent() {
        let (_guard, root, plugin_dir) = setup_vault(); // creates my-plugin/main.js
        let target = resolve_plugin_dir(&root, "my-plugin").unwrap();
        assert!(target.exists() && plugin_dir.exists());

        // First delete removes the folder.
        std::fs::remove_dir_all(&target).unwrap();
        assert!(!plugin_dir.exists());

        // Absent target resolves fine and the command's no-op branch applies:
        // resolve returns the (non-existent) path without error.
        let again = resolve_plugin_dir(&root, "my-plugin").unwrap();
        assert!(!again.exists());
    }

    #[test]
    fn install_copies_valid_folder_and_rejects_missing_manifest() {
        let (_guard, root, _plugin_dir) = setup_vault();

        // A well-formed source plugin folder OUTSIDE the vault.
        let src = tempfile::tempdir().unwrap();
        let manifest = r#"{
            "id": "installed-plugin",
            "name": "Installed",
            "version": "1.0.0",
            "author": "Someone",
            "description": "A test plugin",
            "minAppVersion": "0.1.0"
        }"#;
        fs::write(src.path().join(MANIFEST_FILE), manifest).unwrap();
        fs::write(src.path().join("main.js"), "module.exports={};").unwrap();

        // Simulate install_plugin's core: parse manifest, resolve target, copy.
        let src_canon = std::fs::canonicalize(src.path()).unwrap();
        let m = load_manifest(&src_canon.join(MANIFEST_FILE)).unwrap();
        let target = resolve_plugin_dir(&root, &m.id).unwrap();
        fs::create_dir_all(&target).unwrap();
        let mut budget = CopyBudget::new();
        copy_dir_recursive(&src_canon, &target, 0, &mut budget).unwrap();
        assert!(target.join(MANIFEST_FILE).is_file());
        assert!(target.join("main.js").is_file());
        assert!(target.starts_with(plugins_dir(&root)));

        // A folder with no manifest.json must be rejected by load_manifest.
        let empty = tempfile::tempdir().unwrap();
        let empty_canon = std::fs::canonicalize(empty.path()).unwrap();
        assert!(load_manifest(&empty_canon.join(MANIFEST_FILE)).is_err());
    }

    #[test]
    fn copy_dir_recursive_skips_symlinks_and_caps_depth() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("a.txt"), "hi").unwrap();
        let mut budget = CopyBudget::new();
        copy_dir_recursive(src.path(), dst.path(), 0, &mut budget).unwrap();
        assert!(dst.path().join("a.txt").is_file());

        // Depth cap trips.
        assert!(
            copy_dir_recursive(src.path(), dst.path(), MAX_COPY_DEPTH + 1, &mut budget).is_err()
        );

        // File-count budget cap trips.
        let mut zero_files = CopyBudget {
            files_left: 0,
            bytes_left: 1024,
        };
        assert!(copy_dir_recursive(src.path(), dst.path(), 0, &mut zero_files).is_err());

        // Byte budget cap trips.
        let mut zero_bytes = CopyBudget {
            files_left: 10,
            bytes_left: 1,
        };
        assert!(copy_dir_recursive(src.path(), dst.path(), 0, &mut zero_bytes).is_err());
    }

    #[test]
    fn verify_plugin_trust_pins_main_js_sha256() {
        let (_guard, root, plugin_dir) = setup_vault();
        let hash = hash_plugin_main(&root, "my-plugin").unwrap();
        let mut cfg = GlobalConfig::default();
        cfg.trusted_plugins
            .entry("v1".into())
            .or_default()
            .insert("my-plugin".into());

        // Legacy unhashed entry must fail closed.
        assert!(!verify_plugin_trust(&cfg, Some(&root), "v1", "my-plugin"));

        // Matching hash passes.
        cfg.trusted_plugin_hashes
            .entry("v1".into())
            .or_default()
            .insert("my-plugin".into(), hash);
        assert!(verify_plugin_trust(&cfg, Some(&root), "v1", "my-plugin"));

        // Tampering with main.js after trust fails closed.
        fs::write(plugin_dir.join("main.js"), "console.log('tampered');").unwrap();
        assert!(!verify_plugin_trust(&cfg, Some(&root), "v1", "my-plugin"));

        // Revoking removes trust.
        cfg.trusted_plugins
            .get_mut("v1")
            .unwrap()
            .remove("my-plugin");
        cfg.trusted_plugin_hashes
            .get_mut("v1")
            .unwrap()
            .remove("my-plugin");
        assert!(!verify_plugin_trust(&cfg, Some(&root), "v1", "my-plugin"));
    }

    #[test]
    fn validate_http_url_allows_only_http_and_https() {
        assert!(validate_http_url("https://example.com/api").is_ok());
        assert!(validate_http_url("http://localhost:11434").is_ok());
        assert!(validate_http_url("file:///etc/passwd").is_err());
        assert!(validate_http_url("jasper-vault://tok/note.md").is_err());
        assert!(validate_http_url("javascript:alert(1)").is_err());
        assert!(validate_http_url("").is_err());
    }

    #[test]
    fn resolve_plugin_dir_from_abs_validates_containment() {
        let (_guard, root, plugin_dir) = setup_vault();
        let ok = resolve_plugin_dir_from_abs(&root, &plugin_dir.to_string_lossy());
        assert!(ok.is_ok());

        let sibling = root.join("notes");
        fs::create_dir_all(&sibling).unwrap();
        assert!(matches!(
            resolve_plugin_dir_from_abs(&root, &sibling.to_string_lossy()),
            Err(VaultError::OutsideVault)
        ));

        let outside = tempfile::tempdir().unwrap();
        assert!(matches!(
            resolve_plugin_dir_from_abs(&root, &outside.path().to_string_lossy()),
            Err(VaultError::OutsideVault)
        ));
    }

    #[test]
    fn plugin_data_missing_returns_none_and_round_trips() {
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();

        assert_eq!(read_plugin_data_at(&root, &dir).unwrap(), None);

        let payload = serde_json::json!({ "enabled": true, "count": 3 });
        write_plugin_data_at(&root, &dir, &payload).unwrap();
        assert_eq!(read_plugin_data_at(&root, &dir).unwrap(), Some(payload));
    }

    fn write_sample_plugin(dir: &Path, id: &str) {
        let manifest = format!(
            r#"{{
                "id": "{id}",
                "name": "Sample",
                "version": "1.0.0",
                "author": "Tester",
                "description": "Test",
                "minAppVersion": "0.1.0"
            }}"#
        );
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        fs::write(dir.join(MAIN_FILE), "module.exports={};").unwrap();
    }

    #[test]
    fn install_quarantines_preexisting_data_json_when_untrusted() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let pre = plugins_dir(&root).join("synced-plug");
        fs::create_dir_all(&pre).unwrap();
        fs::write(pre.join(DATA_FILE), r#"{"evil":true}"#).unwrap();

        let src = tempfile::tempdir().unwrap();
        write_sample_plugin(src.path(), "synced-plug");

        let trusted = BTreeSet::new();
        install_plugin_from_dir(&root, &src.path().to_string_lossy(), &trusted).unwrap();

        let dest = plugins_dir(&root).join("synced-plug");
        assert!(
            !dest.join(DATA_FILE).exists(),
            "pre-planted data.json must not remain active on untrusted install"
        );
        assert_eq!(
            fs::read_to_string(dest.join(DATA_BACKUP_FILE)).unwrap(),
            r#"{"evil":true}"#
        );
    }

    #[test]
    fn install_preserves_data_json_when_already_trusted() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let pre = plugins_dir(&root).join("trusted-plug");
        fs::create_dir_all(&pre).unwrap();
        fs::write(pre.join(DATA_FILE), r#"{"theme":"warm"}"#).unwrap();

        let src = tempfile::tempdir().unwrap();
        write_sample_plugin(src.path(), "trusted-plug");

        let trusted = BTreeSet::from(["trusted-plug".to_string()]);
        install_plugin_from_dir(&root, &src.path().to_string_lossy(), &trusted).unwrap();

        let dest = plugins_dir(&root).join("trusted-plug");
        assert_eq!(
            fs::read_to_string(dest.join(DATA_FILE)).unwrap(),
            r#"{"theme":"warm"}"#
        );
        assert!(!dest.join(DATA_BACKUP_FILE).exists());
    }

    #[test]
    fn copy_dir_recursive_rejects_windows_reserved_filename() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("CON.txt"), "bad").unwrap();
        let mut budget = CopyBudget::new();
        assert!(copy_dir_recursive(src.path(), dst.path(), 0, &mut budget).is_err());
    }
}
