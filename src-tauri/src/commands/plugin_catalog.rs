//! Tauri commands for the community plugin catalog. Network policy and
//! validation live in [`crate::plugin_catalog`]; installs reuse
//! [`super::plugins::install_plugin_from_dir`] so synced `data.json`
//! quarantine and the per-device SHA-256 trust gate apply unchanged.

use super::helpers::{blocking, jasper_job};
use super::plugins::{install_plugin_from_dir, sha256_hex, trusted_ids_for_open_vault};
use crate::plugin_catalog::compat::{self, Compat};
use crate::plugin_catalog::flags::{self, Deprecations, Removed};
use crate::plugin_catalog::{self as cat, CatalogEntry, FetchError};
use crate::plugins::{load_manifest, scan_plugins, PluginManifest};
use crate::session::Session;
use crate::VaultError;
use serde::Serialize;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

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

type KillLists = (Deprecations, Removed);
type FlagsCache = Mutex<Option<(Instant, Arc<KillLists>)>>;
static FLAGS_CACHE: FlagsCache = Mutex::new(None);

/// Obsidian's deprecation + removal lists, cached like the catalog. A fetch
/// failure is an error, not an empty list: install fails closed rather than
/// skipping the check.
async fn kill_lists() -> Result<Arc<KillLists>, VaultError> {
    if let Some((at, lists)) = FLAGS_CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        if at.elapsed() < CATALOG_TTL {
            return Ok(lists.clone());
        }
    }
    let lists = tokio::task::spawn_blocking(|| -> Result<KillLists, VaultError> {
        let dep = cat::fetch(flags::DEPRECATION_URL, flags::MAX_FLAGS_BYTES)
            .map_err(|e| fetch_err("deprecation list", e))?;
        let rem = cat::fetch(flags::REMOVED_URL, flags::MAX_FLAGS_BYTES)
            .map_err(|e| fetch_err("removed list", e))?;
        Ok((
            flags::parse_deprecations(&dep).map_err(VaultError::Io)?,
            flags::parse_removed(&rem).map_err(VaultError::Io)?,
        ))
    })
    .await
    .map_err(io)??;
    let lists = Arc::new(lists);
    *FLAGS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), lists.clone()));
    Ok(lists)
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
/// A version on Obsidian's deprecation list is refused. Trust and enabling
/// stay with the caller (same as install-from-folder), which shows `compat`
/// to the user before trusting anything.
#[tauri::command]
pub async fn plugin_catalog_install(
    app: AppHandle,
    state: Session,
    id: String,
    repo: String,
) -> Result<CatalogInstall, VaultError> {
    let (root, _) = super::restricted::unrestricted(&state)?;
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
    let lists = kill_lists().await?;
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
    let downloaded =
        tokio::task::spawn_blocking(move || -> Result<(Compat, String), VaultError> {
            let (remote_id, version) = latest_manifest(&dl_repo)?;
            if remote_id != dl_id {
                return Err(VaultError::InvalidPath(
                    "repo manifest id does not match".into(),
                ));
            }
            if lists.0.is_blocked(&dl_id, &version) {
                return Err(VaultError::InvalidPath(format!(
                    "{dl_id} {version} is on Obsidian's deprecation list"
                )));
            }
            download_release(&dl_tmp, &dl_repo, &version)?;
            let m = load_manifest(&dl_tmp.join("manifest.json")).map_err(io)?;
            if m.id != dl_id || m.version != version {
                return Err(VaultError::InvalidPath(
                    "release manifest does not match".into(),
                ));
            }
            // Already size-capped by download_release.
            let js = std::fs::read(dl_tmp.join("main.js")).map_err(io)?;
            let main_hash = sha256_hex(&js);
            Ok((compat::scan(&js, m.is_desktop_only), main_hash))
        })
        .await
        .map_err(io)?;

    let job_tmp = tmp.clone();
    let result = match downloaded {
        Err(e) => Err(e),
        Ok((compat, main_hash)) => {
            blocking(move || {
                super::restricted::unrestricted(&state)?;
                let trusted = trusted_ids_for_open_vault(&state);
                jasper_job(&state, move |now| {
                    // The user may have switched vaults during the download.
                    if now != root.as_path() {
                        return Err(VaultError::NoVault);
                    }
                    let manifest =
                        install_plugin_from_dir(now, &job_tmp.to_string_lossy(), &trusted)?;
                    Ok(CatalogInstall {
                        manifest,
                        compat,
                        main_hash,
                    })
                })
            })
            .await
        }
    };
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Install result: the manifest fields at the top level (as before) plus
/// the compatibility hint and `main.js` SHA-256 the UI uses to confirm and pin.
#[derive(Debug, Clone, Serialize)]
pub struct CatalogInstall {
    #[serde(flatten)]
    pub manifest: PluginManifest,
    pub compat: Compat,
    pub main_hash: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginFlag {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The installed version is on Obsidian's deprecation list.
    pub deprecated: bool,
    /// Obsidian removed the plugin from its registry, with this reason.
    pub removed_reason: Option<String>,
}

/// Installed plugins that Obsidian has deprecated (this exact version) or
/// removed from its registry. User-initiated, alongside Check for updates;
/// nothing is disabled automatically, the user decides.
#[tauri::command]
pub async fn plugin_catalog_flagged(state: Session) -> Result<Vec<PluginFlag>, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let lists = kill_lists().await?;
    Ok(scan_plugins(&root)
        .into_iter()
        .filter_map(|p| {
            let m = p.manifest;
            let deprecated = lists.0.is_blocked(&m.id, &m.version);
            let removed_reason = lists.1.reason(&m.id).map(str::to_owned);
            (deprecated || removed_reason.is_some()).then_some(PluginFlag {
                id: m.id,
                name: m.name,
                version: m.version,
                deprecated,
                removed_reason,
            })
        })
        .collect())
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
pub async fn plugin_catalog_check_updates(state: Session) -> Result<Vec<PluginUpdate>, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let catalog = catalog().await?;
    // A deprecated latest version is not offered; install would refuse it
    // anyway. If the list is unreachable, install still fails closed.
    let lists = kill_lists().await.ok();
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
                let blocked = lists
                    .as_ref()
                    .is_some_and(|l| l.0.is_blocked(&rid, &latest));
                (rid == m.id
                    && !blocked
                    && cat::compare_versions(&latest, &m.version) == Ordering::Greater)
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
