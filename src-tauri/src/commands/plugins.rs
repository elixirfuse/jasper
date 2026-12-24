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

use crate::session::{Session, VaultSession};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::AppHandle;
use ureq::unversioned::transport::DefaultConnector;

use super::helpers::{jasper_job, with_root};
use super::plugin_pin::PluginPin;
use crate::config::atomic_write_json;
use crate::plugin_net::{Gate, GateResolver};
use crate::plugins::{
    load_community_plugins, load_core_plugins, load_manifest, plugins_dir, save_community_plugins,
    save_core_plugins, scan_plugins, PluginManifest, MANIFEST_FILE,
};
use crate::{GlobalConfig, SettingsError, VaultError};

/// Cap for single plugin code/asset reads (`main.js`, `styles.css`).
const MAX_PLUGIN_FILE_SIZE: u64 = 10 * 1024 * 1024;
/// Cap for plugin `data.json` persistence reads.
const MAX_PLUGIN_DATA_SIZE: u64 = 10 * 1024 * 1024;
const DATA_FILE: &str = "data.json";
const DATA_BACKUP_FILE: &str = "data.json.bak";
const MAIN_FILE: &str = "main.js";
/// Max files/bytes copied by `install_plugin` to bound folder-copy DoS.
const MAX_INSTALL_FILES: usize = 512;
const MAX_INSTALL_BYTES: u64 = 50 * 1024 * 1024;
/// Cap for Rust-proxied `plugin_request_url` HTTP response bodies.
const MAX_HTTP_RESPONSE_BYTES: u64 = 5 * 1024 * 1024;
/// Cap for Rust-proxied `plugin_request_url_stream` HTTP response bodies.
pub(super) const MAX_HTTP_STREAM_BYTES: u64 = 32 * 1024 * 1024;
/// Chunk size read per event during HTTP streaming.
const HTTP_STREAM_CHUNK_BYTES: usize = 32 * 1024;
/// Redirects followed for one plugin request.
pub(super) const MAX_HTTP_REDIRECTS: u32 = 5;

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
pub async fn list_plugins(state: Session) -> Result<Vec<PluginManifest>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let Ok((root, _)) = super::restricted::unrestricted(&state) else {
            return Ok(Vec::new());
        };
        Ok(scan_plugins(&root)
            .into_iter()
            .map(|p| {
                let mut m = p.manifest;
                m.dir = p.dir.to_string_lossy().into_owned();
                m
            })
            .collect())
    })
    .await
}

/// Read the current core plugin enable state (id -> enabled bool). Returns
/// the full map with defaults injected for any missing keys, so the frontend
/// always sees a complete picture even on first launch. High-surface
/// off-by-default core plugins (`web-viewer`, `publish`, `genui`) stay off
/// until explicitly opted in on this device (`GlobalConfig.trusted_core_plugins`).
#[tauri::command]
pub async fn get_core_plugins(state: Session) -> Result<BTreeMap<String, bool>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let trusted = {
            let vid = state.active_vault_id();
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            vid.as_deref()
                .and_then(|v| cfg.trusted_core_plugins.get(v))
                .cloned()
                .unwrap_or_default()
        };
        with_root(&state, |root| {
            let mut states = load_core_plugins(root);
            for &id in crate::plugins::DEVICE_LOCAL_CORE_PLUGINS {
                if !trusted.contains(id) {
                    states.insert(id.to_owned(), false);
                }
            }
            Ok(states)
        })
    })
    .await
}

/// Persist the core plugin enable state. The frontend sends the full map
/// (not a delta) — this atomically writes `.jasper/core-plugins.json` and
/// records per-device opt-in for `DEVICE_LOCAL_CORE_PLUGINS`.
#[tauri::command]
pub async fn set_core_plugins(
    app: AppHandle,
    state: Session,
    states: BTreeMap<String, bool>,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
        let session = state.clone();
        let saved = states.clone();
        jasper_job(&state, move |root| {
            // Same lock as the import's merge, so a replace never lands inside it.
            let _guard = session
                .core_plugins_lock
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            save_core_plugins(root, &saved).map_err(|e| VaultError::Io(e.to_string()))
        })?;
        let mut changed = false;
        {
            let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            let entry = cfg.trusted_core_plugins.entry(vault_id).or_default();
            for &id in crate::plugins::DEVICE_LOCAL_CORE_PLUGINS {
                if let Some(&enabled) = states.get(id) {
                    let was = entry.contains(id);
                    if enabled && !was {
                        entry.insert(id.to_owned());
                        changed = true;
                    } else if !enabled && was {
                        entry.remove(id);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            crate::config::persist(&app, &state.config)
                .map_err(|e| VaultError::Io(e.to_string()))?;
        }
        Ok(())
    })
    .await
}

/// Read the current community plugin enable state (list of enabled plugin
/// ids). Returns an empty list on first launch or corrupt file.
#[tauri::command]
pub async fn get_community_plugins(state: Session) -> Result<Vec<String>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let Ok((root, _)) = super::restricted::unrestricted(&state) else {
            return Ok(Vec::new());
        };
        Ok(load_community_plugins(&root))
    })
    .await
}

/// Persist the community plugin enable state. The frontend sends the full
/// list of enabled ids — this atomically writes `.jasper/community-plugins.json`.
#[tauri::command]
pub async fn set_community_plugins(state: Session, ids: Vec<String>) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let (expected, _) = super::restricted::unrestricted(&state)?;
        jasper_job(&state, move |root| {
            if root != expected {
                return Err(VaultError::NoVault);
            }
            save_community_plugins(root, &ids).map_err(|e| VaultError::Io(e.to_string()))
        })
    })
    .await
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
pub async fn read_plugin_file(
    state: Session,
    dir: String,
    filename: String,
) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        super::restricted::unrestricted(&state)?;
        // Validate filename is a simple leaf name — no path separators.
        if filename.contains('/') || filename.contains('\\') || filename.contains("..") {
            return Err(VaultError::InvalidPath(
                "filename must be a simple leaf name".to_string(),
            ));
        }
        // Plugin executable code must go through `read_trusted_plugin_main`,
        // which enforces the per-device trust + SHA-256 hash gate.
        if filename.eq_ignore_ascii_case("main.js") {
            return Err(VaultError::InvalidPath(
                "main.js must be read via read_trusted_plugin_main".to_string(),
            ));
        }
        with_root(&state, |root| {
            let file_path = resolve_plugin_file(root, &dir, &filename)?;
            let text = jasper_core::vault_io::read_regular_string_capped(
                &file_path,
                MAX_PLUGIN_FILE_SIZE,
                "plugin file",
            )?;
            // Plugin CSS is injected as a <style>; neutralize remote fetch vectors
            // here so the webview never receives them (JS keeps a second layer).
            if filename.eq_ignore_ascii_case("styles.css") {
                return Ok(jasper_ui::css::sanitize_css(&text));
            }
            Ok(text)
        })
    })
    .await
}

/// Canonicalize `dir` and verify it lives under `<vault>/.jasper/plugins`.
/// `plugins_dir(root)`, refused when it (or `.jasper`) is a link that leads
/// out of the vault: a synced vault can ship one, and a new install or a
/// `data.json` write used to land at the link's target. Canonical when it
/// exists; the plain join when nothing is there yet (`create_dir_all` fails
/// on a dangling link, and [`crate::security::ensure_parent_dirs`] creates it
/// contained).
fn contained_plugins_dir(root: &Path) -> Result<PathBuf, VaultError> {
    let base = plugins_dir(root);
    match std::fs::canonicalize(&base) {
        Ok(canon) if canon.starts_with(root) => Ok(canon),
        Ok(_) => Err(VaultError::OutsideVault),
        Err(_) if base.symlink_metadata().is_err() => Ok(base),
        Err(e) => Err(VaultError::Io(e.to_string())),
    }
}

fn resolve_plugin_dir_from_abs(root: &Path, dir: &str) -> Result<PathBuf, VaultError> {
    let canon_dir =
        std::fs::canonicalize(Path::new(dir)).map_err(|e| VaultError::Io(e.to_string()))?;
    let allowed = contained_plugins_dir(root)?;
    // Exactly one level below the plugins root: rejects the root itself (shared
    // `.jasper/plugins/data.json`) and nested dirs that no scan would produce.
    if canon_dir.parent() != Some(allowed.as_path()) {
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
    let read = resolve_plugin_file(root, dir, DATA_FILE).and_then(|file_path| {
        let raw = jasper_core::vault_io::read_regular_string_capped(
            &file_path,
            MAX_PLUGIN_DATA_SIZE,
            "plugin data file",
        )?;
        serde_json::from_str(&raw).map_err(|e| VaultError::Io(e.to_string()))
    });
    // `loadData()` answers a failure with null, so the plugin starts from its
    // defaults and saves those: the next write must keep this file aside.
    crate::config::note_load(&raw_path, read.is_ok());
    read.map(Some)
}

fn write_plugin_data_at(
    root: &Path,
    dir: &str,
    data: &serde_json::Value,
) -> Result<(), VaultError> {
    let canon_dir = resolve_plugin_dir_from_abs(root, dir)?;
    let json = serde_json::to_string_pretty(data).map_err(|e| VaultError::Io(e.to_string()))?;
    // Never save what the next `loadData()` would refuse to read.
    if json.len() as u64 > MAX_PLUGIN_DATA_SIZE {
        return Err(VaultError::Io(format!(
            "plugin data too large: {} bytes (max {MAX_PLUGIN_DATA_SIZE})",
            json.len()
        )));
    }
    atomic_write_json(&canon_dir.join(DATA_FILE), &json).map_err(|e| VaultError::Io(e.to_string()))
}

/// Read and parse `<pluginDir>/data.json` for `Plugin.loadData()`.
/// Returns `Ok(None)` when `data.json` does not yet exist.
#[tauri::command]
pub async fn read_plugin_data(
    state: Session,
    dir: String,
) -> Result<Option<serde_json::Value>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| read_plugin_data_at(root, &dir))
    })
    .await
}

/// Atomically serialize and write `data` to `<pluginDir>/data.json` for `Plugin.saveData()`.
#[tauri::command]
pub async fn write_plugin_data(
    state: Session,
    dir: String,
    data: serde_json::Value,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        // Recorded BEFORE the write is queued (watcher echo suppression).
        with_root(&state, |root| {
            if let Ok(canon_dir) = resolve_plugin_dir_from_abs(root, &dir) {
                if let Ok(rel_dir) = canon_dir.strip_prefix(root) {
                    let rel_data = rel_dir.join(DATA_FILE).to_string_lossy().replace('\\', "/");
                    super::helpers::record_write(&state, &rel_data);
                }
            }
            Ok(())
        })?;
        jasper_job(&state, move |root| write_plugin_data_at(root, &dir, &data))
    })
    .await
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
    let base = contained_plugins_dir(root)?;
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
pub async fn uninstall_plugin(state: Session, plugin_id: String) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        crate::commands::helpers::jasper_job(&state, move |root| {
            let target = resolve_plugin_dir(root, &plugin_id)?;
            if !target.exists() {
                return Ok(()); // idempotent no-op
            }
            std::fs::remove_dir_all(&target).map_err(|e| VaultError::Io(e.to_string()))
        })
    })
    .await
}

/// Install a community plugin from a user-chosen local `folder_path` by copying
/// it into `<vaultRoot>/.jasper/plugins/<manifest.id>/`. The source folder must
/// contain a valid `manifest.json` (parsed + validated by [`load_manifest`],
/// same rules as the scan). Re-installing an existing id overwrites it (so this
/// doubles as a local update). Returns the parsed [`PluginManifest`] with `dir`
/// populated so the frontend can enable/trust/load without re-listing. `NoVault`
/// if no vault is open; `NotFound` if the folder or its manifest is missing;
/// `InvalidPath` if the manifest id isn't a safe folder name.
/// Atomically swap `tmp` into `target` by moving any existing `target` to
/// `backup` first and restoring `backup` if renaming `tmp` fails.
///
/// With `keep_own`, files that only the old folder had (caches, user files the
/// plugin wrote itself) move into the new one before the old one is deleted.
fn swap_dir_with_backup(
    tmp: &Path,
    target: &Path,
    backup: &Path,
    keep_own: bool,
) -> std::io::Result<()> {
    if backup.symlink_metadata().is_ok() {
        let _ = std::fs::remove_dir_all(backup);
    }
    let had_existing = target.symlink_metadata().is_ok();
    if had_existing {
        std::fs::rename(target, backup)?;
    }
    match std::fs::rename(tmp, target) {
        Ok(()) => {
            if had_existing {
                // The new version is in place either way. A failed move leaves
                // the old folder on disk rather than deleting what is in it.
                match keep_own.then(|| move_missing(backup, target, true)) {
                    Some(Err(e)) => eprintln!("plugin files left in {backup:?}: {e}"),
                    _ => {
                        let _ = std::fs::remove_dir_all(backup);
                    }
                }
            }
            Ok(())
        }
        Err(e) => {
            if had_existing {
                let _ = std::fs::rename(backup, target);
            }
            Err(e)
        }
    }
}

/// Move entries of `old` that `new` does not have. Files of the release itself
/// are not the plugin's own: a stylesheet dropped by the update must go.
fn move_missing(old: &Path, new: &Path, top: bool) -> std::io::Result<()> {
    for entry in std::fs::read_dir(old)? {
        let entry = entry?;
        let name = entry.file_name();
        let ty = entry.file_type()?;
        if ty.is_symlink()
            || (top
                && [MANIFEST_FILE, MAIN_FILE, "styles.css"]
                    .iter()
                    .any(|f| name == *f))
        {
            continue;
        }
        let to = new.join(&name);
        match to.symlink_metadata() {
            Err(_) => std::fs::rename(entry.path(), &to)?,
            Ok(there) if there.is_dir() && ty.is_dir() => move_missing(&entry.path(), &to, false)?,
            Ok(_) => {} // shipped by the update
        }
    }
    Ok(())
}

/// State-free core of [`install_plugin`]. Copies a validated local plugin
/// folder into `<vault>/.jasper/plugins/<manifest.id>/`.
///
/// When the plugin is NOT yet per-device trusted (`!trusted_ids.contains(&id)`),
/// any pre-existing synced `data.json` (either already on disk in `target` or
/// bundled in `src`) is quarantined as `data.json.bak` instead of staying active
/// as `data.json` (Obsidian 1.15.1 parity: prevents a hostile synced vault from
/// pre-configuring a newly-installed plugin). When already trusted (update),
/// existing `data.json` is preserved if the update bundle does not ship one, and
/// so is every other file the plugin made itself.
///
/// Call it as a mutation-worker job (`helpers::jasper_job`): a `saveData` that
/// lands between the copy and the swap would be lost with the old folder.
pub(crate) fn install_plugin_from_dir(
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
    // Create `.jasper/plugins` contained before anything is written under it.
    let rel = plugins_dir(Path::new("")).join(&manifest.id);
    crate::security::ensure_parent_dirs(root, &rel.to_string_lossy())?;
    let base = contained_plugins_dir(root)?;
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
            let backup = base.join(format!(
                ".{}.bak-{}-{}",
                manifest.id,
                std::process::id(),
                nanos
            ));
            swap_dir_with_backup(&tmp, &target, &backup, already_trusted)
        })
        .map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp); // don't leak the temp dir
            VaultError::Io(e.to_string())
        })?;

    manifest.dir = target.to_string_lossy().into_owned();
    Ok(manifest)
}

/// Per-device trusted plugin ids for the open vault (empty if none).
pub(crate) fn trusted_ids_for_open_vault(state: &VaultSession) -> BTreeSet<String> {
    let vault_id = state.active_vault_id();
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    vault_id
        .as_deref()
        .and_then(|vid| cfg.approved_plugins.get(vid))
        .cloned()
        .unwrap_or_default()
}

/// Result returned by [`install_plugin`]: manifest fields at the top level
/// plus compatibility scan and `main.js` SHA-256 so the UI can confirm and pin
/// the exact reviewed bytes.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledPlugin {
    #[serde(flatten)]
    pub manifest: PluginManifest,
    pub compat: crate::plugin_catalog::compat::Compat,
    pub main_hash: String,
}

#[tauri::command]
pub async fn install_plugin(
    state: Session,
    folder_path: String,
) -> Result<InstalledPlugin, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (expected, _) = super::restricted::unrestricted(&state)?;
        let trusted_ids = trusted_ids_for_open_vault(&state);
        crate::commands::helpers::jasper_job(&state, move |root| {
            if root != expected {
                return Err(VaultError::NoVault);
            }
            let manifest = install_plugin_from_dir(root, &folder_path, &trusted_ids)?;
            let bytes = read_plugin_main(root, &manifest.id)?;
            let main_hash = sha256_hex(&bytes);
            let compat = crate::plugin_catalog::compat::scan(&bytes, manifest.is_desktop_only);
            Ok(InstalledPlugin {
                manifest,
                compat,
                main_hash,
            })
        })
    })
    .await
}

// ── Per-device plugin consent (EH-0003 consent gate + TOFU SHA-256) ──────
//
// Community plugins (user-installed under `.jasper/plugins/`) require
// per-device trust recorded in `jasper.json`'s `approved_plugins` AND a
// matching TOFU SHA-256 digest of `main.js` in `trusted_plugin_hashes`.
// That ensures a synced vault cannot silently swap `main.js` under an
// already-trusted plugin id. The runtime and permissions its manifest declares
// are pinned with it (`plugin_pin.rs`).

/// Read `<vault>/.jasper/plugins/<plugin_id>/main.js` once, size-capped.
pub(crate) fn read_plugin_main(root: &Path, plugin_id: &str) -> Result<Vec<u8>, VaultError> {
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
    // Re-check after read: the file may have grown between stat and read.
    if bytes.len() as u64 > MAX_PLUGIN_FILE_SIZE {
        return Err(VaultError::Io("plugin main.js too large".to_string()));
    }
    Ok(bytes)
}

/// Lowercase hex SHA-256.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

/// Read and validate `<vault>/.jasper/plugins/<plugin_id>/manifest.json`. The
/// folder is what gets trusted, so a manifest naming another id is refused.
pub(super) fn read_plugin_manifest(
    root: &Path,
    plugin_id: &str,
) -> Result<PluginManifest, VaultError> {
    let dir = resolve_plugin_dir(root, plugin_id)?;
    let path = resolve_plugin_file(root, &dir.to_string_lossy(), MANIFEST_FILE)?;
    let manifest = load_manifest(&path).map_err(|e| VaultError::Io(e.to_string()))?;
    if manifest.id != plugin_id {
        return Err(VaultError::InvalidPath(
            "plugin manifest id does not match its folder".into(),
        ));
    }
    Ok(manifest)
}

/// Per-device trust state of a community plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTrustStatus {
    /// Id trusted, and `main.js` and the declared permissions match the pin.
    Trusted,
    /// Never trusted on this device (or legacy unhashed entry).
    Untrusted,
    /// Trusted, but `main.js` or the permissions in `manifest.json` changed
    /// (or a file vanished) since trust was recorded,
    /// e.g. a sync client pulled an update. Needs review + re-trust.
    Changed,
}

/// Pure trust classifier against the live plugin (`None` = unreadable).
fn classify_trust(
    cfg: &GlobalConfig,
    vault_id: &str,
    plugin_id: &str,
    live: Option<&PluginPin>,
) -> PluginTrustStatus {
    match PluginPin::stored(cfg, vault_id, plugin_id) {
        None => PluginTrustStatus::Untrusted,
        Some(pinned) if live == Some(&pinned) => PluginTrustStatus::Trusted,
        Some(_) => PluginTrustStatus::Changed,
    }
}

/// Trust status for `plugin_id` in the vault at `vault_root`. Default-deny.
fn plugin_trust_status_at(
    cfg: &GlobalConfig,
    vault_root: Option<&Path>,
    vault_id: &str,
    plugin_id: &str,
) -> PluginTrustStatus {
    let Some(root) = vault_root else {
        return PluginTrustStatus::Untrusted;
    };
    if PluginPin::stored(cfg, vault_id, plugin_id).is_none() {
        return PluginTrustStatus::Untrusted; // skip the read for the common case
    }
    let live = PluginPin::live(root, plugin_id).ok();
    classify_trust(cfg, vault_id, plugin_id, live.as_ref())
}

/// Pure trust predicate: requires both id membership and matching `main.js` SHA-256.
#[cfg(test)]
fn verify_plugin_trust(
    cfg: &GlobalConfig,
    vault_root: Option<&Path>,
    vault_id: &str,
    plugin_id: &str,
) -> bool {
    plugin_trust_status_at(cfg, vault_root, vault_id, plugin_id) == PluginTrustStatus::Trusted
}

/// The open vault's `(root, id)` only when `vault_id` names it. Trust is keyed
/// by vault id but hashed against the open vault's files; a mismatched id
/// would compare one vault's pin against another vault's `main.js`.
pub(super) fn active_vault_for(state: &VaultSession, vault_id: &str) -> Option<PathBuf> {
    let (root, active) = super::restricted::unrestricted(state).ok()?;
    (active == vault_id).then_some(root)
}

/// Whether `plugin_id` is per-device trusted for `vault_id` and matches its
/// pin. Default-deny. `vault_id` must be the open vault.
#[tauri::command]
pub async fn is_plugin_trusted(state: Session, vault_id: String, plugin_id: String) -> bool {
    crate::commands::helpers::blocking(move || {
        trust_status_of(&state, &vault_id, &plugin_id) == PluginTrustStatus::Trusted
    })
    .await
}

/// Body of the two trust-status commands. The config is SNAPSHOTTED: holding
/// the global config lock across the `main.js` read + hash would, on a
/// stalled vault, hang every other thread that touches the config.
fn trust_status_of(state: &VaultSession, vault_id: &str, plugin_id: &str) -> PluginTrustStatus {
    let root = active_vault_for(state, vault_id);
    let cfg = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    plugin_trust_status_at(&cfg, root.as_deref(), vault_id, plugin_id)
}

/// Like [`is_plugin_trusted`] but distinguishes "never trusted" from
/// "trusted, but changed since", so the UI can ask for a re-review.
#[tauri::command]
pub async fn plugin_trust_status(
    state: Session,
    vault_id: String,
    plugin_id: String,
) -> PluginTrustStatus {
    crate::commands::helpers::blocking(move || trust_status_of(&state, &vault_id, &plugin_id)).await
}

/// A trusted plugin as the loader runs it. The manifest comes along because it
/// picks the runtime: the page must not decide that from a second, unverified
/// read.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrustedPlugin {
    pub code: String,
    pub manifest: PluginManifest,
}

/// Verify-then-return in ONE read: the bytes hashed are the bytes evaluated.
/// Checking trust with [`is_plugin_trusted`] and then reading the files
/// separately leaves a window where a sync client can swap them.
fn read_trusted_plugin_at(
    cfg: &GlobalConfig,
    root: &Path,
    vault_id: &str,
    plugin_id: &str,
) -> Result<TrustedPlugin, VaultError> {
    if PluginPin::stored(cfg, vault_id, plugin_id).is_none() {
        return Err(VaultError::InvalidPath(format!(
            "plugin {plugin_id} is not trusted on this device"
        )));
    }
    let bytes = read_plugin_main(root, plugin_id)?;
    let manifest = read_plugin_manifest(root, plugin_id)?;
    let live = PluginPin::of(&bytes, &manifest);
    if classify_trust(cfg, vault_id, plugin_id, Some(&live)) != PluginTrustStatus::Trusted {
        return Err(VaultError::InvalidPath(format!(
            "plugin {plugin_id} changed since it was trusted"
        )));
    }
    let code = String::from_utf8(bytes)
        .map_err(|_| VaultError::Io("plugin main.js is not UTF-8".into()))?;
    Ok(TrustedPlugin { code, manifest })
}

/// Return a trusted plugin's `main.js` and manifest for the loader to run,
/// verified against the pin in the same read.
#[tauri::command]
pub async fn read_trusted_plugin_main(
    state: Session,
    plugin_id: String,
) -> Result<TrustedPlugin, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (vault_root, vault_id) = super::restricted::unrestricted(&state)?;
        // Snapshot config so the lock isn't held across file IO.
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let plugin = read_trusted_plugin_at(&cfg, &vault_root, &vault_id, &plugin_id)?;
        super::restricted::check_approval(&state, &cfg, &vault_id, &plugin_id)?;
        Ok(plugin)
    })
    .await
}

/// Per-plugin trust status, live `main.js` SHA-256, and compatibility hint for
/// Settings > Community plugins.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct PluginStatusInfo {
    pub trust_status: PluginTrustStatus,
    pub main_hash: Option<String>,
    pub compat: crate::plugin_catalog::compat::Compat,
}

fn collect_plugin_statuses_at(
    cfg: &GlobalConfig,
    root: &Path,
    vault_id: Option<&str>,
) -> BTreeMap<String, PluginStatusInfo> {
    let mut out = BTreeMap::new();
    for p in scan_plugins(root) {
        let m = p.manifest;
        let bytes = read_plugin_main(root, &m.id).ok();
        let live = bytes.as_deref().map(|b| PluginPin::of(b, &m));
        let compat = bytes
            .as_deref()
            .map(|b| crate::plugin_catalog::compat::scan(b, m.is_desktop_only))
            .unwrap_or_else(|| crate::plugin_catalog::compat::Compat {
                desktop_only: m.is_desktop_only,
                unsupported_modules: Vec::new(),
            });
        let trust_status = match vault_id {
            Some(vid) => classify_trust(cfg, vid, &m.id, live.as_ref()),
            None => PluginTrustStatus::Untrusted,
        };
        out.insert(
            m.id,
            PluginStatusInfo {
                trust_status,
                main_hash: live.map(|pin| pin.main_hash),
                compat,
            },
        );
    }
    out
}

/// Return per-plugin trust status, live `main.js` SHA-256, and compat scan
/// for every installed plugin in the open vault.
#[tauri::command]
pub async fn list_plugin_statuses(
    state: Session,
) -> Result<BTreeMap<String, PluginStatusInfo>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let Ok((root, vault_id)) = super::restricted::unrestricted(&state) else {
            return Ok(BTreeMap::new());
        };
        let cfg = state
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        Ok(collect_plugin_statuses_at(&cfg, &root, Some(&vault_id)))
    })
    .await
}

/// Revoke per-device trust and the pin for `plugin_id` under `vault_id`.
#[tauri::command]
pub fn revoke_plugin_trust(
    app: AppHandle,
    state: Session,
    vault_id: String,
    plugin_id: String,
) -> Result<(), SettingsError> {
    {
        let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        PluginPin::forget(&mut cfg, &vault_id, &plugin_id);
        if let Some(saved) = cfg.plugin_permissions.get_mut(&vault_id) {
            saved.connect.remove(&plugin_id);
            saved.exec.remove(&plugin_id);
        }
    }
    state.plugin_net().forget_plugin(&plugin_id);
    state.plugin_exec().stop_plugin(&plugin_id);
    state.plugin_fs().revoke_plugin(&plugin_id);
    state.plugin_tokens().revoke_plugin(&plugin_id);
    crate::config::persist(&app, &state.config)?;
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
    /// Binary request body (`ArrayBuffer` in `requestUrl`). Wins over `body`.
    pub body_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginHttpResponse {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub text: String,
    /// Raw body, base64. A `Vec<u8>` would serialize as a JSON number array
    /// (~4x the payload for a 5 MB response).
    pub bytes_base64: String,
}

/// Standard base64 (RFC 4648, padded). Hand-rolled: `base64` is only a
/// dev-dependency and this is reused across plugin commands.
pub(crate) fn base64_encode(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 {
            T[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[n as usize & 63] as char
        } else {
            '='
        });
    }
    out
}

pub(super) fn validate_http_url(url: &str) -> Result<(), VaultError> {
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

/// The agent behind `plugin_request_url`. Every limit lives here, so the
/// tests run against the same agent the command uses.
pub(super) fn plugin_http_agent(gate: Arc<Gate>) -> ureq::Agent {
    let config = crate::http_agent::config()
        .timeout_connect(Some(Duration::from_secs(10)))
        // The whole exchange, redirects and body included (ureq 2 `timeout`).
        .timeout_global(Some(Duration::from_secs(30)))
        .max_redirects(MAX_HTTP_REDIRECTS)
        // Plugins read error statuses themselves (`requestUrl` with
        // `throw: false`), as they did through ureq 2's `Error::Status`.
        .http_status_as_error(false)
        // ureq 2 sent any method; plugins may use WebDAV or custom verbs.
        .allow_non_standard_methods(true)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), GateResolver::new(gate))
}

/// The agent behind `plugin_request_url_stream`. Same limits as
/// [`plugin_http_agent`] except a longer global timeout for SSE/chunked bodies.
pub(super) fn plugin_http_stream_agent(gate: Arc<Gate>) -> ureq::Agent {
    let config = crate::http_agent::config()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(120)))
        .max_redirects(MAX_HTTP_REDIRECTS)
        .http_status_as_error(false)
        .allow_non_standard_methods(true)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::new(), GateResolver::new(gate))
}

fn build_plugin_request(
    req: &PluginHttpRequest,
) -> Result<ureq::http::Request<Option<&[u8]>>, VaultError> {
    let method = req
        .method
        .as_deref()
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let mut builder = ureq::http::Request::builder()
        .method(method.as_str())
        .uri(req.url.trim());
    for (k, v) in req.headers.iter().flatten() {
        builder = builder.header(k, v);
    }
    let body = req
        .body_bytes
        .as_deref()
        .or(req.body.as_deref().map(str::as_bytes));
    builder
        .body(body)
        .map_err(|e| VaultError::Io(format!("invalid HTTP request: {e}")))
}

fn collect_response_headers(resp: &ureq::http::Response<ureq::Body>) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    for (name, value) in resp.headers() {
        if let Ok(value) = value.to_str() {
            headers
                .entry(name.as_str().to_owned())
                .or_insert_with(|| value.to_owned());
        }
    }
    headers
}

/// Blocking half of `plugin_request_url`. The URL has been validated.
pub(super) fn send_plugin_request(
    agent: &ureq::Agent,
    req: &PluginHttpRequest,
) -> Result<PluginHttpResponse, VaultError> {
    let built = build_plugin_request(req)?;
    let (parts, body) = built.into_parts();
    // `()` sends no body at all; an empty Vec would still send
    // `Content-Length: 0`, which ureq 2's `call()` never did.
    let outcome = match body {
        Some(bytes) => agent.run(ureq::http::Request::from_parts(parts, bytes)),
        None => agent.run(ureq::http::Request::from_parts(parts, ())),
    };
    let resp = outcome.map_err(|e| VaultError::Io(e.to_string()))?;
    let status = resp.status().as_u16();
    let headers = collect_response_headers(&resp);
    // `into_reader` has no limit of its own: the `take` is the cap, and it
    // stops reading one byte past it.
    let mut buf = Vec::new();
    resp.into_body()
        .into_reader()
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
        bytes_base64: base64_encode(&buf),
    })
}

/// Streaming half of `plugin_request_url_stream`. Reads in 32 KiB chunks,
/// checks `cancel` before and after each read, and enforces `MAX_HTTP_STREAM_BYTES`.
pub(super) fn send_plugin_request_stream(
    agent: &ureq::Agent,
    req: &PluginHttpRequest,
    cancel: &std::sync::atomic::AtomicBool,
    mut on_headers: impl FnMut(u16, BTreeMap<String, String>),
    mut on_chunk: impl FnMut(&[u8]),
) -> Result<(), VaultError> {
    use std::sync::atomic::Ordering;
    if cancel.load(Ordering::SeqCst) {
        return Err(VaultError::Io("HTTP stream aborted".to_string()));
    }
    let built = build_plugin_request(req)?;
    let (parts, body) = built.into_parts();
    let outcome = match body {
        Some(bytes) => agent.run(ureq::http::Request::from_parts(parts, bytes)),
        None => agent.run(ureq::http::Request::from_parts(parts, ())),
    };
    let resp = outcome.map_err(|e| VaultError::Io(e.to_string()))?;
    let status = resp.status().as_u16();
    let headers = collect_response_headers(&resp);
    on_headers(status, headers);
    let mut reader = resp.into_body().into_reader();
    let mut buf = vec![0u8; HTTP_STREAM_CHUNK_BYTES];
    let mut total: u64 = 0;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(VaultError::Io("HTTP stream aborted".to_string()));
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| VaultError::Io(e.to_string()))?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_HTTP_STREAM_BYTES {
            return Err(VaultError::Io(format!(
                "HTTP stream exceeds max size ({MAX_HTTP_STREAM_BYTES} bytes)"
            )));
        }
        if cancel.load(Ordering::SeqCst) {
            return Err(VaultError::Io("HTTP stream aborted".to_string()));
        }
        on_chunk(&buf[..n]);
    }
    Ok(())
}

#[cfg(test)]
#[path = "plugins_http_tests.rs"]
mod http_tests;

#[cfg(test)]
mod tests {
    use super::*;
    // Only the unix-gated symlink tests use it; ungated, Windows clippy fails.
    #[cfg(unix)]
    use crate::config::VAULT_CONFIG_DIR;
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
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            r#"{"id":"my-plugin","name":"My Plugin"}"#,
        )
        .unwrap();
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
        let hash = PluginPin::live(&root, "my-plugin").unwrap().main_hash;
        let mut cfg = GlobalConfig::default();
        cfg.unrestricted_vaults.insert("v1".into());
        cfg.approved_plugins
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
        cfg.approved_plugins
            .get_mut("v1")
            .unwrap()
            .remove("my-plugin");
        cfg.trusted_plugin_hashes
            .get_mut("v1")
            .unwrap()
            .remove("my-plugin");
        assert!(!verify_plugin_trust(&cfg, Some(&root), "v1", "my-plugin"));
    }

    // The trust pin stored in jasper.json is this exact string, so a sha2 /
    // digest upgrade that changed the output type or its formatting would
    // silently mark every trusted plugin `changed`. FIPS 180-2 vectors.
    #[test]
    fn sha256_hex_matches_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            crate::publish::sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn base64_encode_matches_rfc4648_vectors() {
        for (i, o) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(i.as_bytes()), o);
        }
        assert_eq!(base64_encode(&[0xff, 0xfe, 0x00]), "//4A");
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

    #[test]
    fn plugin_data_that_did_not_load_survives_the_next_save() {
        let (_guard, root, plugin_dir) = setup_vault();
        let dir = plugin_dir.to_string_lossy().into_owned();
        let file = plugin_dir.join(DATA_FILE);
        let big = format!(
            "{{\"k\":\"{}\"}}",
            "x".repeat(MAX_PLUGIN_DATA_SIZE as usize)
        );
        fs::write(&file, &big).unwrap();

        assert!(read_plugin_data_at(&root, &dir).is_err());
        write_plugin_data_at(&root, &dir, &serde_json::json!({"defaults": true})).unwrap();

        let kept: Vec<_> = fs::read_dir(&plugin_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".unreadable-"))
            .collect();
        assert_eq!(kept.len(), 1);
        assert!(fs::read_to_string(kept[0].path()).unwrap() == big);

        // Data the next load would refuse is not written over good data.
        let too_big = serde_json::json!({"k": "x".repeat(MAX_PLUGIN_DATA_SIZE as usize)});
        assert!(write_plugin_data_at(&root, &dir, &too_big).is_err());
        assert_eq!(
            read_plugin_data_at(&root, &dir).unwrap(),
            Some(serde_json::json!({"defaults": true}))
        );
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

    /// A synced vault can ship `.jasper/plugins` as a symlink. Installing a
    /// new plugin used to create `<link target>/<id>/` because the base was
    /// never checked: only an id that already existed was canonicalized.
    #[cfg(unix)]
    #[test]
    fn install_refuses_a_symlinked_plugins_folder() {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.join(VAULT_CONFIG_DIR)).unwrap();
        std::os::unix::fs::symlink(outside.path(), plugins_dir(&root)).unwrap();
        let src = tempfile::tempdir().unwrap();
        write_sample_plugin(src.path(), "new-plug");

        let result =
            install_plugin_from_dir(&root, &src.path().to_string_lossy(), &BTreeSet::new());

        assert!(
            matches!(result, Err(VaultError::OutsideVault)),
            "{result:?}"
        );
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn plugin_data_refuses_a_symlinked_plugins_folder() {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir_all(outside.path().join("p")).unwrap();
        fs::create_dir_all(root.join(VAULT_CONFIG_DIR)).unwrap();
        std::os::unix::fs::symlink(outside.path(), plugins_dir(&root)).unwrap();
        let dir = plugins_dir(&root).join("p").to_string_lossy().into_owned();

        let result = write_plugin_data_at(&root, &dir, &serde_json::json!({"a": 1}));

        assert!(result.is_err(), "{result:?}");
        assert!(!outside.path().join("p").join(DATA_FILE).exists());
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

    /// Plugins keep caches, indexes and user files in their own folder; an
    /// update that replaced the folder deleted them.
    #[test]
    fn update_keeps_files_the_plugin_made_itself() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let dest = plugins_dir(&root).join("own-files");
        write_sample_plugin(&dest, "own-files");
        fs::write(dest.join("styles.css"), "old").unwrap();
        fs::create_dir_all(dest.join("cache/deep")).unwrap();
        fs::write(dest.join("cache/deep/index.json"), "mine").unwrap();
        fs::write(dest.join("cache/shipped.json"), "old").unwrap();
        fs::write(dest.join("words.txt"), "mine").unwrap();

        let src = tempfile::tempdir().unwrap();
        write_sample_plugin(src.path(), "own-files");
        fs::create_dir_all(src.path().join("cache")).unwrap();
        fs::write(src.path().join("cache/shipped.json"), "new").unwrap();

        let trusted = BTreeSet::from(["own-files".to_string()]);
        install_plugin_from_dir(&root, &src.path().to_string_lossy(), &trusted).unwrap();

        let read = |rel: &str| fs::read_to_string(dest.join(rel)).ok();
        assert_eq!(read("words.txt").as_deref(), Some("mine"));
        assert_eq!(read("cache/deep/index.json").as_deref(), Some("mine"));
        assert_eq!(read("cache/shipped.json").as_deref(), Some("new"));
        assert_eq!(read("styles.css"), None, "a dropped stylesheet must go");
        let hidden = fs::read_dir(plugins_dir(&root)).unwrap().flatten();
        assert!(!hidden
            .map(|e| e.file_name())
            .any(|n| n.to_string_lossy().contains(".bak-")));
    }

    fn trusted_cfg(root: &Path) -> GlobalConfig {
        let mut cfg = GlobalConfig::default();
        cfg.unrestricted_vaults.insert("v1".into());
        PluginPin::live(root, "my-plugin")
            .unwrap()
            .store(&mut cfg, "v1", "my-plugin");
        cfg
    }

    const WORKER: &str = r#"{"id":"my-plugin","name":"W","jasper":{"runtime":"worker","permissions":{"net":["a.test"]}}}"#;

    #[test]
    fn a_manifest_that_changes_permissions_or_runtime_is_no_longer_trusted() {
        let (_guard, root, plugin_dir) = setup_vault();
        let write = |text: &str| fs::write(plugin_dir.join(MANIFEST_FILE), text).unwrap();
        let status =
            |cfg: &GlobalConfig| plugin_trust_status_at(cfg, Some(&root), "v1", "my-plugin");
        write(WORKER);
        let cfg = trusted_cfg(&root);
        assert_eq!(status(&cfg), PluginTrustStatus::Trusted);
        let loaded = read_trusted_plugin_at(&cfg, &root, "v1", "my-plugin").unwrap();
        // As plugin_loader.js reads it.
        let sent = serde_json::to_value(&loaded).unwrap();
        assert_eq!(sent["code"], "console.log('hi');");
        assert_eq!(sent["manifest"]["jasper"]["runtime"], "worker");

        for changed in [
            &WORKER.replace("a.test", "b.test"),
            &WORKER.replace(r#""net":["a.test"]"#, r#""net":["a.test"],"exec":["bash"]"#),
            &WORKER.replace(r#""runtime":"worker","#, ""),
            r#"{"id":"my-plugin","name":"W"}"#,
            r#"{"id":"other","name":"W"}"#,
            "not json",
        ] {
            write(changed);
            assert_eq!(status(&cfg), PluginTrustStatus::Changed, "{changed}");
            assert!(read_trusted_plugin_at(&cfg, &root, "v1", "my-plugin").is_err());
        }

        // Fields that grant nothing change with every release.
        write(&WORKER.replace(r#""name":"W""#, r#""name":"W2","version":"2.0.0""#));
        assert_eq!(status(&cfg), PluginTrustStatus::Trusted);
    }

    #[test]
    fn a_pin_without_permissions_asks_again_only_when_some_are_declared() {
        let (_guard, root, plugin_dir) = setup_vault();
        let mut cfg = trusted_cfg(&root);
        // As written by a version that did not record permissions.
        cfg.trusted_plugin_permissions.clear();
        let status =
            |cfg: &GlobalConfig| plugin_trust_status_at(cfg, Some(&root), "v1", "my-plugin");
        assert_eq!(status(&cfg), PluginTrustStatus::Trusted);
        fs::write(plugin_dir.join(MANIFEST_FILE), WORKER).unwrap();
        assert_eq!(status(&cfg), PluginTrustStatus::Changed);
    }

    #[test]
    fn read_trusted_main_returns_verified_source() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let cfg = trusted_cfg(&root);
        assert_eq!(
            read_trusted_plugin_at(&cfg, &root, "v1", "my-plugin")
                .unwrap()
                .code,
            "console.log('hi');"
        );
    }

    #[test]
    fn read_trusted_main_rejects_untrusted_tampered_and_other_vault() {
        let (_guard, root, plugin_dir) = setup_vault();
        let cfg = trusted_cfg(&root);
        // Pinned under v1 only.
        assert!(read_trusted_plugin_at(&cfg, &root, "v2", "my-plugin").is_err());
        assert!(
            read_trusted_plugin_at(&GlobalConfig::default(), &root, "v1", "my-plugin").is_err()
        );
        fs::write(plugin_dir.join("main.js"), "steal()").unwrap();
        assert!(read_trusted_plugin_at(&cfg, &root, "v1", "my-plugin").is_err());
    }

    #[test]
    fn trust_status_distinguishes_untrusted_and_changed() {
        let (_guard, root, plugin_dir) = setup_vault();
        let cfg = trusted_cfg(&root);
        assert_eq!(
            plugin_trust_status_at(&cfg, Some(&root), "v1", "my-plugin"),
            PluginTrustStatus::Trusted
        );
        assert_eq!(
            plugin_trust_status_at(&cfg, Some(&root), "v1", "other"),
            PluginTrustStatus::Untrusted
        );
        assert_eq!(
            plugin_trust_status_at(&cfg, None, "v1", "my-plugin"),
            PluginTrustStatus::Untrusted
        );
        fs::write(plugin_dir.join("main.js"), "changed()").unwrap();
        assert_eq!(
            plugin_trust_status_at(&cfg, Some(&root), "v1", "my-plugin"),
            PluginTrustStatus::Changed
        );
        fs::remove_file(plugin_dir.join("main.js")).unwrap();
        assert_eq!(
            plugin_trust_status_at(&cfg, Some(&root), "v1", "my-plugin"),
            PluginTrustStatus::Changed
        );
    }

    #[test]
    fn resolve_plugin_dir_from_abs_rejects_root_and_nested() {
        let (_guard, root, plugin_dir) = setup_vault();
        let nested = plugin_dir.join("sub");
        fs::create_dir_all(&nested).unwrap();
        for bad in [plugins_dir(&root), nested] {
            assert!(matches!(
                resolve_plugin_dir_from_abs(&root, &bad.to_string_lossy()),
                Err(VaultError::OutsideVault)
            ));
        }
    }

    #[test]
    fn copy_dir_recursive_rejects_windows_reserved_filename() {
        let src = tempfile::tempdir().unwrap();
        let dst = tempfile::tempdir().unwrap();
        fs::write(src.path().join("CON.txt"), "bad").unwrap();
        let mut budget = CopyBudget::new();
        assert!(copy_dir_recursive(src.path(), dst.path(), 0, &mut budget).is_err());
    }

    #[test]
    fn swap_dir_with_backup_restores_existing_when_rename_fails() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("plug");
        let missing_tmp = dir.path().join("missing-tmp");
        let backup = dir.path().join(".plug.bak");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("main.js"), "original()").unwrap();

        let res = swap_dir_with_backup(&missing_tmp, &target, &backup, true);
        assert!(res.is_err());
        assert_eq!(
            fs::read_to_string(target.join("main.js")).unwrap(),
            "original()"
        );
        assert!(!backup.exists());
    }

    #[test]
    fn reinstall_plugin_replaces_files_without_leaving_backup_dir() {
        let (_guard, root, _plugin_dir) = setup_vault();
        let src = tempfile::tempdir().unwrap();
        write_sample_plugin(src.path(), "reinstall-plug");
        let trusted = BTreeSet::new();
        install_plugin_from_dir(&root, &src.path().to_string_lossy(), &trusted).unwrap();

        fs::write(src.path().join("main.js"), "console.log('v2');").unwrap();
        install_plugin_from_dir(&root, &src.path().to_string_lossy(), &trusted).unwrap();

        let dest = plugins_dir(&root).join("reinstall-plug");
        assert_eq!(
            fs::read_to_string(dest.join("main.js")).unwrap(),
            "console.log('v2');"
        );
        let leftovers: Vec<_> = fs::read_dir(plugins_dir(&root))
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".bak-"))
            .collect();
        assert!(leftovers.is_empty(), "leftover backups: {leftovers:?}");
    }

    #[test]
    fn collect_plugin_statuses_reports_trust_hash_and_compat() {
        let (_guard, root, plugin_dir) = setup_vault();
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            r#"{"id":"my-plugin","name":"My Plugin","version":"1.0.0","isDesktopOnly":true}"#,
        )
        .unwrap();
        fs::write(plugin_dir.join(MAIN_FILE), "require('electron');").unwrap();
        let cfg = trusted_cfg(&root);
        let statuses = collect_plugin_statuses_at(&cfg, &root, Some("v1"));
        let info = statuses.get("my-plugin").expect("status present");
        assert_eq!(info.trust_status, PluginTrustStatus::Trusted);
        assert!(info.main_hash.is_some());
        assert!(info.compat.desktop_only);
        assert_eq!(
            info.compat.unsupported_modules,
            vec!["electron".to_string()]
        );
    }
}
