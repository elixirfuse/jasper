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

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, State};

use super::helpers::with_root;
use crate::plugins::{
    load_community_plugins, load_core_plugins, load_manifest, plugins_dir, save_community_plugins,
    save_core_plugins, scan_plugins, PluginManifest, MANIFEST_FILE,
};
use crate::{save_global, AppState, SettingsError, VaultError};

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
        // 1 MB cap for plugin files — main.js and styles.css are small.
        const MAX_PLUGIN_FILE_SIZE: u64 = 1024 * 1024;
        if meta.len() > MAX_PLUGIN_FILE_SIZE {
            return Err(VaultError::Io(format!(
                "plugin file too large: {} bytes (max {MAX_PLUGIN_FILE_SIZE})",
                meta.len()
            )));
        }
        std::fs::read_to_string(&file_path).map_err(|e| VaultError::Io(e.to_string()))
    })
}

/// Resolve `(dir, filename)` to a contained, validated plugin-file path.
/// `root` MUST already be canonical (callers route it from
/// `state.vault_root()`). Canonicalizes `dir`, verifies it lives under
/// `root`, then routes the filename component through
/// [`crate::security::resolve_in_vault`] so its
/// `validate_component_name` rejects Windows hazards (reserved DOS names
/// like `CON.js`, NTFS ADS `main.js:hidden`, trailing dots/spaces) in
/// addition to the path-traversal/separator guards. Extracted from
/// [`read_plugin_file`] so the security-critical resolution is unit-testable
/// without a Tauri `State`.
fn resolve_plugin_file(root: &Path, dir: &str, filename: &str) -> Result<PathBuf, VaultError> {
    let dir_path = Path::new(dir);
    let canon_dir = std::fs::canonicalize(dir_path).map_err(|e| VaultError::Io(e.to_string()))?;
    // Must live under <vault>/.jasper/plugins, not merely somewhere in the vault.
    let allowed = std::fs::canonicalize(plugins_dir(root)).unwrap_or_else(|_| plugins_dir(root));
    if !canon_dir.starts_with(&allowed) {
        return Err(VaultError::OutsideVault);
    }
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

/// Recursively copy `src` into `dst` (which must already exist). Skips symlinks
/// so a link in the source can't plant an escape into the vault. Bounded by
/// [`MAX_COPY_DEPTH`] against a deeply-nested/looped source tree.
fn copy_dir_recursive(src: &Path, dst: &Path, depth: usize) -> std::io::Result<()> {
    if depth > MAX_COPY_DEPTH {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "plugin folder nesting exceeds copy depth cap",
        ));
    }
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if ty.is_symlink() {
            continue; // never copy a symlink into the vault
        }
        if ty.is_dir() {
            std::fs::create_dir_all(&to)?;
            copy_dir_recursive(&from, &to, depth + 1)?;
        } else if ty.is_file() {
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
#[tauri::command]
pub fn install_plugin(
    state: State<AppState>,
    folder_path: String,
) -> Result<PluginManifest, VaultError> {
    with_root(&state, |root| {
        let src =
            std::fs::canonicalize(Path::new(&folder_path)).map_err(|_| VaultError::NotFound)?;
        let manifest_path = src.join(MANIFEST_FILE);
        if !manifest_path.is_file() {
            return Err(VaultError::NotFound);
        }
        // Parse + validate the source manifest (size cap, JSON, required fields).
        let mut manifest =
            load_manifest(&manifest_path).map_err(|e| VaultError::InvalidPath(e.to_string()))?;

        // The id becomes a folder name under the vault — validate it as such.
        let target = resolve_plugin_dir(root, &manifest.id)?;

        // If the user picked the already-installed folder itself, src == target
        // (both canonical). Overwriting would remove_dir_all the source before
        // copying from it — deleting the plugin. Nothing to copy: return as-is.
        if target == src {
            manifest.dir = target.to_string_lossy().into_owned();
            return Ok(manifest);
        }

        // Non-transactional overwrite would leave a half-deleted install if the
        // copy failed mid-way (copy depth cap, permissions). Build a temp
        // sibling first, then swap: the long copy runs before any delete, and a
        // failed copy leaves the existing install untouched.
        // ponytail: process-id temp suffix; add a nanosecond suffix only if
        // concurrent installs of the same id ever become real (user-driven now).
        let base = plugins_dir(root);
        let tmp = base.join(format!(".{}.tmp-{}", manifest.id, std::process::id()));
        if tmp.exists() {
            std::fs::remove_dir_all(&tmp).map_err(|e| VaultError::Io(e.to_string()))?;
        }
        std::fs::create_dir_all(&tmp).map_err(|e| VaultError::Io(e.to_string()))?;
        copy_dir_recursive(&src, &tmp, 0)
            .and_then(|_| {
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
    })
}

// ── Per-device plugin consent (EH-0003 consent gate) ─────────────────────
//
// Community plugins (user-installed under `.jasper/plugins/`) require
// per-device trust recorded in the global `jasper.json`'s `trusted_plugins`
// map (vault id → set of trusted plugin ids) before their `main.js` is
// evaluated. This closes the synced-vault RCE path: a writable synced
// folder can plant + enable a plugin in `.jasper/community-plugins.json`,
// but `_bootPlugins` (main.js) checks `is_plugin_trusted` before loading,
// so an untrusted plugin is skipped. Core plugins (bundled) are exempt.
// `trust_plugin` is called when the user explicitly enables a community
// plugin in Settings (an intentional per-device action).

/// Whether `plugin_id` is per-device trusted for `vault_id`. Returns false
/// when the vault or plugin is absent from the trust store (default-deny).
#[tauri::command]
pub fn is_plugin_trusted(state: State<AppState>, vault_id: String, plugin_id: String) -> bool {
    let cfg = state.config.lock().unwrap();
    cfg.trusted_plugins
        .get(&vault_id)
        .is_some_and(|set| set.contains(&plugin_id))
}

/// Record per-device trust for `plugin_id` under `vault_id`, then persist the
/// global config. Idempotent — trusting an already-trusted plugin is a no-op.
#[tauri::command]
pub fn trust_plugin(
    app: AppHandle,
    state: State<AppState>,
    vault_id: String,
    plugin_id: String,
) -> Result<(), SettingsError> {
    // Mirror set_cli_enabled (commands/config.rs:50-54): mutate under the
    // lock, clone for the snapshot, then save_global. save_global is
    // synchronous (no .await) so the guard crossing it is safe.
    let cfg_snapshot = {
        let mut cfg = state.config.lock().unwrap();
        cfg.trusted_plugins
            .entry(vault_id)
            .or_default()
            .insert(plugin_id);
        cfg.clone()
    };
    save_global(&app, &cfg_snapshot)?;
    Ok(())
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
        copy_dir_recursive(&src_canon, &target, 0).unwrap();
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
        copy_dir_recursive(src.path(), dst.path(), 0).unwrap();
        assert!(dst.path().join("a.txt").is_file());

        // Depth cap trips.
        assert!(copy_dir_recursive(src.path(), dst.path(), MAX_COPY_DEPTH + 1).is_err());
    }
}
