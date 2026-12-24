//! Tauri command surface for the community theme system (theme system Phase C).
//!
//! Thin wrapper over [`crate::themes`]: exposes the discovered
//! `.jasper/themes/*/manifest.json` list, reads a theme's `theme.css` (with a
//! size cap + remote-reference rejection), and opens the themes folder in the
//! OS file manager for the Settings "Manage" button.

use crate::session::Session;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use super::helpers::with_root;
use crate::themes::{
    contains_remote_reference, scan_themes, themes_dir, ThemeManifest, MAX_THEME_CSS_SIZE,
    THEME_CSS_FILE,
};
use crate::{GlobalConfig, VaultError};

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn read_theme_css_checked(root: &Path, dir: &str) -> Result<(String, String, String), VaultError> {
    let file_path = resolve_theme_css(root, dir)?;
    let theme_name = file_path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .ok_or_else(|| VaultError::InvalidPath("invalid theme directory name".into()))?
        .to_owned();
    let css = jasper_core::vault_io::read_regular_string_capped(
        &file_path,
        MAX_THEME_CSS_SIZE,
        "theme.css",
    )?;
    if contains_remote_reference(&css) {
        return Err(VaultError::InvalidPath(
            "theme.css references a remote resource (@import or off-origin url())".to_string(),
        ));
    }
    let hash = sha256_hex(css.as_bytes());
    Ok((theme_name, css, hash))
}

fn is_theme_hash_trusted(cfg: &GlobalConfig, vault_id: &str, name: &str, hash: &str) -> bool {
    cfg.trusted_themes
        .get(vault_id)
        .and_then(|m| m.get(name))
        .is_some_and(|pinned| pinned == hash)
}

/// List every well-formed theme found under `<vaultRoot>/.jasper/themes/`.
/// `NoVault` if no vault is open. A malformed/foreign-named theme is silently
/// skipped by [`scan_themes`] rather than surfaced as an error here.
#[tauri::command]
pub async fn list_themes(state: Session) -> Result<Vec<ThemeManifest>, VaultError> {
    crate::commands::helpers::blocking(move || {
        if super::restricted::unrestricted(&state).is_err() {
            return Ok(Vec::new());
        }
        let (vault_id, trusted_map) = {
            let vid = state.active_vault_id();
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            let map = vid
                .as_deref()
                .and_then(|v| cfg.trusted_themes.get(v))
                .cloned()
                .unwrap_or_default();
            (vid, map)
        };
        with_root(&state, |root| {
            Ok(scan_themes(root)
                .into_iter()
                .map(|t| {
                    let mut m = t.manifest;
                    let dir_str = t.dir.to_string_lossy().into_owned();
                    m.trusted = vault_id.is_some()
                        && trusted_map.get(&m.name).is_some_and(|pinned| {
                            read_theme_css_checked(root, &dir_str)
                                .is_ok_and(|(_, _, hash)| &hash == pinned)
                        });
                    m.dir = dir_str;
                    m
                })
                .collect())
        })
    })
    .await
}

/// Record per-device trust for a community theme's current `theme.css` SHA-256
/// digest in `jasper.json`. Called only on explicit user selection in Settings.
#[tauri::command]
pub async fn trust_theme(app: AppHandle, state: Session, dir: String) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, vault_id) = super::restricted::unrestricted(&state)?;
        let (theme_name, _, hash) = read_theme_css_checked(&root, &dir)?;
        {
            let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.trusted_themes
                .entry(vault_id)
                .or_default()
                .insert(theme_name, hash);
        }
        crate::config::persist(&app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;
        Ok(())
    })
    .await
}

/// Read a community theme's `theme.css`. `dir` is the absolute theme folder
/// (as returned by [`list_themes`]). Returns the CSS text.
///
/// **Security:** `dir` is canonicalized and verified inside the vault root;
/// the `theme.css` leaf is routed through [`crate::security::resolve_in_vault`]
/// (rejects Windows filename hazards + re-verifies containment); the read is
/// regular-file-checked and capped at [`MAX_THEME_CSS_SIZE`]; the file is
/// rejected outright if it references a remote resource
/// ([`contains_remote_reference`]); and its SHA-256 digest must match the
/// per-device trust pin in `jasper.json`.
#[tauri::command]
pub async fn read_theme_css(state: Session, dir: String) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, vault_id) = super::restricted::unrestricted(&state)?;
        let (theme_name, css, hash) = read_theme_css_checked(&root, &dir)?;
        let trusted = {
            let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            is_theme_hash_trusted(&cfg, &vault_id, &theme_name, &hash)
        };
        if !trusted {
            return Err(VaultError::InvalidPath(format!(
                "theme {theme_name} is not trusted on this device"
            )));
        }
        Ok(css)
    })
    .await
}

/// Resolve `<dir>/theme.css` to a contained, validated path. `root` MUST be
/// canonical. Same shape as `commands::plugins::resolve_plugin_file`.
fn resolve_theme_css(root: &Path, dir: &str) -> Result<PathBuf, VaultError> {
    let canon_dir =
        std::fs::canonicalize(Path::new(dir)).map_err(|e| VaultError::Io(e.to_string()))?;
    let base = themes_dir(root);
    let allowed = match std::fs::canonicalize(&base) {
        Ok(canon) if canon.starts_with(root) => canon,
        Ok(_) => return Err(VaultError::OutsideVault),
        Err(_) if base.symlink_metadata().is_err() => base,
        Err(e) => return Err(VaultError::Io(e.to_string())),
    };
    if canon_dir.parent() != Some(allowed.as_path()) {
        return Err(VaultError::OutsideVault);
    }
    let rel_dir = canon_dir
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?;
    let rel_str = rel_dir
        .join(THEME_CSS_FILE)
        .to_string_lossy()
        .replace('\\', "/");
    crate::security::resolve_in_vault(root, &rel_str)
}

/// Open `<vaultRoot>/.jasper/themes/` in the OS file manager (Settings →
/// Appearance → Themes → Manage). Creates the folder if absent so first use
/// doesn't fail. Rust-side opener needs no capability grant (see
/// `nav_policy.rs`).
#[tauri::command]
pub fn open_themes_folder(app: AppHandle, state: Session) -> Result<(), VaultError> {
    with_root(&state, |root| {
        let rel = themes_dir(Path::new(""));
        let dir = crate::security::app_folder_to_open(root, &rel.to_string_lossy())?;
        app.opener()
            .open_path(dir.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| VaultError::Io(e.to_string()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::themes_dir;
    use std::fs;

    fn setup_theme() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let vault = tempfile::tempdir().unwrap();
        let root = vault.path().canonicalize().unwrap();
        let dir = themes_dir(&root).join("my-theme");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("theme.css"), "body{color:var(--text-normal)}").unwrap();
        (vault, root, dir)
    }

    #[test]
    fn resolve_accepts_normal_theme_css() {
        let (_g, root, dir) = setup_theme();
        let resolved = resolve_theme_css(&root, &dir.to_string_lossy()).unwrap();
        assert!(resolved.starts_with(&root));
        assert_eq!(resolved.file_name().unwrap(), "theme.css");
    }

    #[test]
    fn resolve_rejects_dir_outside_vault() {
        let (_g, root, _dir) = setup_theme();
        let outside = tempfile::tempdir().unwrap();
        assert!(matches!(
            resolve_theme_css(&root, &outside.path().to_string_lossy()),
            Err(VaultError::OutsideVault)
        ));
    }
}
