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
    load_community_plugins, load_core_plugins, save_community_plugins, save_core_plugins,
    scan_plugins, PluginManifest,
};
use crate::{save_global, AppState, SettingsError, VaultError};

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
    if !canon_dir.starts_with(root) {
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
}
