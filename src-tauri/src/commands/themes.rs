//! Tauri command surface for the community theme system (theme system Phase C).
//!
//! Thin wrapper over [`crate::themes`]: exposes the discovered
//! `.jasper/themes/*/manifest.json` list, reads a theme's `theme.css` (with a
//! size cap + remote-reference rejection), and opens the themes folder in the
//! OS file manager for the Settings "Manage" button.

use crate::session::Session;
use std::path::{Path, PathBuf};

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use super::helpers::with_root;
use crate::themes::{
    contains_remote_reference, scan_themes, themes_dir, ThemeManifest, MAX_THEME_CSS_SIZE,
    THEME_CSS_FILE,
};
use crate::VaultError;

/// List every well-formed theme found under `<vaultRoot>/.jasper/themes/`.
/// `NoVault` if no vault is open. A malformed/foreign-named theme is silently
/// skipped by [`scan_themes`] rather than surfaced as an error here.
#[tauri::command]
pub async fn list_themes(state: Session) -> Result<Vec<ThemeManifest>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| {
            Ok(scan_themes(root)
                .into_iter()
                .map(|t| {
                    let mut m = t.manifest;
                    m.dir = t.dir.to_string_lossy().into_owned();
                    m
                })
                .collect())
        })
    })
    .await
}

/// Read a community theme's `theme.css`. `dir` is the absolute theme folder
/// (as returned by [`list_themes`]). Returns the CSS text.
///
/// **Security:** `dir` is canonicalized and verified inside the vault root;
/// the `theme.css` leaf is routed through [`crate::security::resolve_in_vault`]
/// (rejects Windows filename hazards + re-verifies containment); the read is
/// stat-capped at [`MAX_THEME_CSS_SIZE`]; and the file is rejected outright if
/// it references a remote resource ([`contains_remote_reference`]) — defense in
/// depth over the CSP, mirroring Obsidian's no-remote-resources theme policy.
#[tauri::command]
pub async fn read_theme_css(state: Session, dir: String) -> Result<String, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_root(&state, |root| {
            let file_path = resolve_theme_css(root, &dir)?;
            let meta = std::fs::metadata(&file_path).map_err(|_| VaultError::NotFound)?;
            if meta.len() > MAX_THEME_CSS_SIZE {
                return Err(VaultError::Io(format!(
                    "theme.css too large: {} bytes (max {MAX_THEME_CSS_SIZE})",
                    meta.len()
                )));
            }
            let css =
                std::fs::read_to_string(&file_path).map_err(|e| VaultError::Io(e.to_string()))?;
            if contains_remote_reference(&css) {
                return Err(VaultError::InvalidPath(
                    "theme.css references a remote resource (@import or off-origin url())"
                        .to_string(),
                ));
            }
            Ok(css)
        })
    })
    .await
}

/// Resolve `<dir>/theme.css` to a contained, validated path. `root` MUST be
/// canonical. Same shape as `commands::plugins::resolve_plugin_file`.
fn resolve_theme_css(root: &Path, dir: &str) -> Result<PathBuf, VaultError> {
    let canon_dir =
        std::fs::canonicalize(Path::new(dir)).map_err(|e| VaultError::Io(e.to_string()))?;
    let allowed = std::fs::canonicalize(themes_dir(root)).unwrap_or_else(|_| themes_dir(root));
    if !canon_dir.starts_with(&allowed) {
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
