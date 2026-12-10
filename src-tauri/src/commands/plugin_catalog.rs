//! Tauri commands for the community plugin catalog. Network policy and
//! validation live in [`crate::plugin_catalog`]; installs reuse
//! [`super::plugins::install_plugin_from_dir`] so synced `data.json`
//! quarantine and the per-device SHA-256 trust gate apply unchanged.

use super::plugins::{install_plugin_from_dir, trusted_ids_for_open_vault};
use crate::plugin_catalog::{self as cat, CatalogEntry, FetchError};
use crate::plugins::{load_manifest, scan_plugins, PluginManifest};
use crate::{AppState, VaultError};
use serde::Serialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

/// The registry changes slowly; reuse a fetch for this long.
const CATALOG_TTL: Duration = Duration::from_secs(15 * 60);
type CatalogCache = Mutex<Option<(Instant, Arc<Vec<CatalogEntry>>)>>;
static CATALOG_CACHE: CatalogCache = Mutex::new(None);

fn io(e: impl std::fmt::Display) -> VaultError {
    VaultError::Io(e.to_string())
}

fn fetch_err(what: &str, e: FetchError) -> VaultError {
    VaultError::Io(format!("{what}: {e}"))
}

async fn catalog() -> Result<Arc<Vec<CatalogEntry>>, VaultError> {
    if let Some((at, list)) = CATALOG_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        if at.elapsed() < CATALOG_TTL {
            return Ok(list.clone());
        }
    }
    let list = tokio::task::spawn_blocking(|| {
        let bytes = cat::fetch(cat::CATALOG_URL, cat::MAX_CATALOG_BYTES)
            .map_err(|e| fetch_err("catalog", e))?;
        cat::parse_catalog(&bytes).map_err(VaultError::Io)
    })
    .await
    .map_err(io)??;
    let list = Arc::new(list);
    *CATALOG_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), list.clone()));
    Ok(list)
}

/// The plugin's current manifest from its repo's default branch. Returns
/// `(id, version)` after validating both.
fn latest_manifest(repo: &str) -> Result<(String, String), VaultError> {
    let url =
        cat::latest_manifest_url(repo).ok_or_else(|| VaultError::InvalidPath("bad repo".into()))?;
    let bytes = cat::fetch(&url, cat::MAX_MANIFEST_BYTES).map_err(|e| fetch_err("manifest", e))?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).map_err(io)?;
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_owned();
    let version = v
        .get("version")
        .and_then(|x| x.as_str())
        .unwrap_or_default()
        .to_owned();
    if !cat::is_valid_id(&id) || !cat::is_valid_version(&version) {
        return Err(VaultError::InvalidPath(
            "remote manifest has an invalid id or version".into(),
        ));
    }
    Ok((id, version))
}

/// Download one release's files into `dir` (created here). styles.css is
/// optional; manifest.json and main.js are required.
fn download_release(dir: &Path, repo: &str, version: &str) -> Result<(), VaultError> {
    std::fs::create_dir_all(dir).map_err(io)?;
    for (file, cap, required) in [
        ("manifest.json", cat::MAX_MANIFEST_BYTES, true),
        ("main.js", cat::MAX_MAIN_JS_BYTES, true),
        ("styles.css", cat::MAX_STYLES_BYTES, false),
    ] {
        let url = cat::release_file_url(repo, version, file)
            .ok_or_else(|| VaultError::InvalidPath("bad repo or version".into()))?;
        match cat::fetch(&url, cap) {
            Ok(bytes) => {
                use std::io::Write;
                let mut f = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(dir.join(file))
                    .map_err(io)?;
                f.write_all(&bytes).map_err(io)?;
            }
            Err(FetchError::NotFound) if !required => {}
            Err(e) => return Err(fetch_err(file, e)),
        }
    }
    Ok(())
}

/// The full registry (id, name, author, description, repo). Cached.
#[tauri::command]
pub async fn plugin_catalog_list() -> Result<Vec<CatalogEntry>, VaultError> {
    Ok(catalog().await?.as_ref().clone())
}

/// Install (or update) catalog plugin `id` from GitHub repo `repo` at the
/// version its default-branch manifest declares. The downloaded manifest
/// must carry the same id and version, and `repo` must be the one the
/// registry lists for `id` (the webview cannot point an id at another repo).
/// Trust and enabling stay with the caller (same as install-from-folder).
#[tauri::command]
pub async fn plugin_catalog_install(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    repo: String,
) -> Result<PluginManifest, VaultError> {
    if !cat::is_valid_id(&id) || !cat::is_valid_repo(&repo) {
        return Err(VaultError::InvalidPath("invalid plugin id or repo".into()));
    }
    let listed = catalog()
        .await?
        .iter()
        .any(|e| e.id == id && e.repo == repo);
    if !listed {
        return Err(VaultError::InvalidPath(
            "plugin is not in the community catalog".into(),
        ));
    }
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let tmp: PathBuf = app
        .path()
        .app_cache_dir()
        .map_err(io)?
        .join("plugin-downloads")
        .join(format!("{id}-{nanos}"));

    let (dl_id, dl_repo, dl_tmp) = (id.clone(), repo.clone(), tmp.clone());
    let downloaded = tokio::task::spawn_blocking(move || -> Result<(), VaultError> {
        let (remote_id, version) = latest_manifest(&dl_repo)?;
        if remote_id != dl_id {
            return Err(VaultError::InvalidPath(
                "repo manifest id does not match".into(),
            ));
        }
        download_release(&dl_tmp, &dl_repo, &version)?;
        let m = load_manifest(&dl_tmp.join("manifest.json")).map_err(io)?;
        if m.id != dl_id || m.version != version {
            return Err(VaultError::InvalidPath(
                "release manifest does not match".into(),
            ));
        }
        Ok(())
    })
    .await
    .map_err(io)?;

    let result = downloaded.and_then(|()| {
        // The user may have switched vaults during the download.
        if state.vault_root().as_deref() != Some(root.as_path()) {
            return Err(VaultError::NoVault);
        }
        let trusted = trusted_ids_for_open_vault(&state);
        install_plugin_from_dir(&root, &tmp.to_string_lossy(), &trusted)
    });
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginUpdate {
    pub id: String,
    pub name: String,
    pub repo: String,
    pub current: String,
    pub latest: String,
}

/// Installed plugins that the catalog lists and whose repo manifest declares
/// a newer version. A plugin whose check fails is skipped, not fatal.
#[tauri::command]
pub async fn plugin_catalog_check_updates(
    state: State<'_, AppState>,
) -> Result<Vec<PluginUpdate>, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let catalog = catalog().await?;
    let candidates: Vec<(PluginManifest, String)> = scan_plugins(&root)
        .into_iter()
        .filter_map(|p| {
            let repo = catalog.iter().find(|e| e.id == p.manifest.id)?.repo.clone();
            Some((p.manifest, repo))
        })
        .collect();
    tokio::task::spawn_blocking(move || {
        candidates
            .into_iter()
            .filter_map(|(m, repo)| {
                let (rid, latest) = latest_manifest(&repo).ok()?;
                (rid == m.id && cat::compare_versions(&latest, &m.version) == Ordering::Greater)
                    .then_some(PluginUpdate {
                        id: m.id,
                        name: m.name,
                        repo,
                        current: m.version,
                        latest,
                    })
            })
            .collect()
    })
    .await
    .map_err(io)
}
