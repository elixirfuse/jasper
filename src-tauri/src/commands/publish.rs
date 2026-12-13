//! Tauri command handlers for Jasper Publish.

use crate::session::{Session, VaultSession};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use super::fs::reindex_written;
use super::helpers::{clone_root, jasper_job, record_write, run_mutation, with_cache_read};
use crate::publish::diff::{CompareResult, PublishScanResult, MAX_PUBLISH_FILE_SIZE};
use crate::publish::generator::{
    apply_publish_changes, rebuild_site, ChangeAction, PublishApplySummary,
};
use crate::publish::manifest::read_snapshot;
use crate::publish::{
    load_publish_config, normalize_folder_filter, start_preview, update_publish_config,
    validate_base_url, validate_output_dir, validate_slug, PreviewStatus, PublishConfig,
    PublishSite, SiteOptions,
};
use crate::{fsio, new_vault_id, VaultError};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishSiteView {
    #[serde(flatten)]
    pub site: PublishSite,
    pub output_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishConfigView {
    pub active_site_id: Option<String>,
    pub sites: Vec<PublishSiteView>,
    pub preview: PreviewStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickedOutputDir {
    pub name: String,
    pub path: String,
}

fn preview_status_of(state: &VaultSession) -> PreviewStatus {
    state
        .publish
        .preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|h| h.status())
        .unwrap_or_else(PreviewStatus::stopped)
}

fn output_dir_for_site(state: &VaultSession, vault_id: &str, site_id: &str) -> Option<PathBuf> {
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    cfg.publish_targets
        .get(vault_id)
        .and_then(|m| m.get(site_id))
        .map(PathBuf::from)
}

fn resolve_site_and_dir(
    state: &VaultSession,
    site_id: Option<&str>,
) -> Result<(PathBuf, String, PublishSite, PathBuf), VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let cfg = load_publish_config(&root);
    let target_id = site_id
        .map(str::to_owned)
        .or(cfg.active_site_id.clone())
        .ok_or_else(|| VaultError::InvalidPath("no publish site configured".into()))?;
    let site = cfg
        .sites
        .into_iter()
        .find(|s| s.id == target_id)
        .ok_or(VaultError::NotFound)?;
    let out_dir = output_dir_for_site(state, &vault_id, &site.id)
        .ok_or_else(|| VaultError::InvalidPath("no output folder configured for site".into()))?;
    let canon_out = validate_output_dir(&root, &out_dir)?;
    Ok((root, vault_id, site, canon_out))
}

fn build_config_view(state: &VaultSession) -> Result<PublishConfigView, VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let cfg = load_publish_config(&root);
    let targets = {
        let g = state.config.lock().unwrap_or_else(|e| e.into_inner());
        g.publish_targets
            .get(&vault_id)
            .cloned()
            .unwrap_or_default()
    };
    let sites = cfg
        .sites
        .into_iter()
        .map(|site| {
            let output_dir = targets.get(&site.id).cloned();
            PublishSiteView { site, output_dir }
        })
        .collect();
    Ok(PublishConfigView {
        active_site_id: cfg.active_site_id,
        sites,
        preview: preview_status_of(state),
    })
}

#[tauri::command]
pub async fn publish_get_config(state: Session) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || build_config_view(&state)).await
}

#[tauri::command]
pub async fn publish_pick_output_dir(
    app: AppHandle,
    state: Session,
    site_id: Option<String>,
) -> Result<Option<PickedOutputDir>, VaultError> {
    let root = clone_root(&state)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let picked = app.dialog().file().blocking_pick_folder();
    let Some(picked) = picked else {
        return Ok(None);
    };
    let raw_path = picked
        .into_path()
        .map_err(|_| VaultError::InvalidPath("picked path is not a local folder".into()))?;
    let canon = validate_output_dir(&root, &raw_path)?;
    let path_str = canon.to_string_lossy().into_owned();
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path_str.clone());

    if let Some(id) = site_id {
        {
            let mut g = state.config.lock().unwrap_or_else(|e| e.into_inner());
            g.publish_targets
                .entry(vault_id)
                .or_default()
                .insert(id, path_str.clone());
        }
        crate::config::persist(&app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;
    } else {
        *state
            .publish
            .pending_output_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(canon);
    }

    Ok(Some(PickedOutputDir {
        name,
        path: path_str,
    }))
}

/// One change to `.jasper/publish.json` as a single mutation-worker job
/// (`helpers::jasper_job`), under the config lock the other publish commands
/// share. `f` returning `Err` saves nothing.
fn edit_publish_config<T, F>(state: &Session, f: F) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce(&std::path::Path, &mut PublishConfig) -> Result<T, VaultError> + Send + 'static,
{
    let session = state.clone();
    jasper_job(state, move |root| {
        update_publish_config(root, &session.publish.config_lock, |cfg| f(root, cfg))
    })
}

#[tauri::command]
pub async fn publish_create_site(
    app: AppHandle,
    state: Session,
    name: String,
    slug: String,
    base_url: String,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
        let slug = validate_slug(&slug)?;
        let base_url = validate_base_url(&base_url)?;
        let clean_name = name.trim();
        let display_name = if clean_name.is_empty() {
            slug.clone()
        } else {
            clean_name.to_owned()
        };

        let session = state.clone();
        let (id, canon_out) = edit_publish_config(&state, move |root, cfg| {
            if cfg.sites.iter().any(|s| s.slug == slug) {
                return Err(VaultError::AlreadyExists);
            }

            let pending = session
                .publish
                .pending_output_dir
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let out_dir = pending.ok_or_else(|| {
                VaultError::InvalidPath(
                    "please choose an output folder before creating a site".into(),
                )
            })?;
            let canon_out = validate_output_dir(root, &out_dir)?;

            let id = new_vault_id();
            let options = SiteOptions {
                site_name: display_name.clone(),
                ..Default::default()
            };
            cfg.sites.push(PublishSite {
                id: id.clone(),
                slug,
                name: display_name,
                base_url,
                options,
                included_folders: Vec::new(),
                excluded_folders: Vec::new(),
            });
            cfg.active_site_id = Some(id.clone());
            Ok((id, canon_out))
        })?;

        {
            let mut g = state.config.lock().unwrap_or_else(|e| e.into_inner());
            g.publish_targets
                .entry(vault_id)
                .or_default()
                .insert(id, canon_out.to_string_lossy().into_owned());
        }
        crate::config::persist(&app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;

        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_update_site(
    state: Session,
    site_id: String,
    name: String,
    slug: String,
    base_url: String,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        let slug = validate_slug(&slug)?;
        let base_url = validate_base_url(&base_url)?;
        edit_publish_config(&state, move |_, cfg| {
            if cfg.sites.iter().any(|s| s.id != site_id && s.slug == slug) {
                return Err(VaultError::AlreadyExists);
            }
            let site = cfg
                .sites
                .iter_mut()
                .find(|s| s.id == site_id)
                .ok_or(VaultError::NotFound)?;
            site.slug = slug;
            if !name.trim().is_empty() {
                site.name = name.trim().to_owned();
            }
            site.base_url = base_url;
            Ok(())
        })?;
        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_delete_site(
    app: AppHandle,
    state: Session,
    site_id: String,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
        let removed_id = site_id.clone();
        edit_publish_config(&state, move |_, cfg| {
            let before = cfg.sites.len();
            cfg.sites.retain(|s| s.id != removed_id);
            if cfg.sites.len() == before {
                return Err(VaultError::NotFound);
            }
            if cfg.active_site_id.as_deref() == Some(removed_id.as_str()) {
                cfg.active_site_id = cfg.sites.first().map(|s| s.id.clone());
            }
            Ok(())
        })?;

        let stop_preview = state
            .publish
            .preview
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|h| h.site_id == site_id);
        if stop_preview {
            if let Some(h) = state
                .publish
                .preview
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()
            {
                h.stop();
            }
        }

        {
            let mut g = state.config.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(map) = g.publish_targets.get_mut(&vault_id) {
                map.remove(&site_id);
            }
        }
        crate::config::persist(&app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;
        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_set_active_site(
    state: Session,
    site_id: String,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        edit_publish_config(&state, move |_, cfg| {
            if !cfg.sites.iter().any(|s| s.id == site_id) {
                return Err(VaultError::NotFound);
            }
            cfg.active_site_id = Some(site_id);
            Ok(())
        })?;
        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_set_filters(
    state: Session,
    site_id: String,
    included: Vec<String>,
    excluded: Vec<String>,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        edit_publish_config(&state, move |_, cfg| {
            let site = cfg
                .sites
                .iter_mut()
                .find(|s| s.id == site_id)
                .ok_or(VaultError::NotFound)?;
            site.included_folders = included
                .iter()
                .map(|s| normalize_folder_filter(s))
                .collect::<Result<Vec<_>, _>>()?;
            site.excluded_folders = excluded
                .iter()
                .map(|s| normalize_folder_filter(s))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(())
        })?;
        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_save_options(
    state: Session,
    site_id: String,
    mut options: SiteOptions,
) -> Result<PublishConfigView, VaultError> {
    crate::commands::helpers::blocking(move || {
        let root = clone_root(&state)?;
        let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
        options.sanitize();
        let edited_id = site_id.clone();
        let updated_site = edit_publish_config(&state, move |_, cfg| {
            let site = cfg
                .sites
                .iter_mut()
                .find(|s| s.id == edited_id)
                .ok_or(VaultError::NotFound)?;
            site.options = options;
            Ok(site.clone())
        })?;

        if let Some(out_dir) = output_dir_for_site(&state, &vault_id, &site_id) {
            if let Ok(canon_out) = validate_output_dir(&root, &out_dir) {
                let _ = with_cache_read(&state, |cache| {
                    rebuild_site(&root, &canon_out, &updated_site, cache)
                });
            }
        }
        build_config_view(&state)
    })
    .await
}

#[tauri::command]
pub async fn publish_scan_changes(
    state: Session,
    site_id: Option<String>,
) -> Result<PublishScanResult, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, _, site, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
        with_cache_read(&state, |cache| {
            crate::publish::scan_changes(&root, &out_dir, &site, cache)
        })
    })
    .await
}

#[tauri::command]
pub async fn publish_find_linked(
    state: Session,
    site_id: Option<String>,
    selected_paths: Vec<String>,
) -> Result<Vec<String>, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, _, site, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
        with_cache_read(&state, |cache| {
            let scan = crate::publish::scan_changes(&root, &out_dir, &site, cache)?;
            Ok(crate::publish::find_linked_files(
                &selected_paths,
                &scan.items,
                cache,
            ))
        })
    })
    .await
}

#[tauri::command]
pub async fn publish_apply_changes(
    app: AppHandle,
    state: Session,
    site_id: Option<String>,
    actions: Vec<ChangeAction>,
) -> Result<PublishApplySummary, VaultError> {
    let (root, _, site, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = state
            .publish
            .running_cancel
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            return Err(VaultError::AlreadyExists);
        }
        *slot = Some(Arc::clone(&cancel));
    }

    let cache_snapshot = with_cache_read(&state, |c| Ok(c.clone()))?;
    let cancel_bg = Arc::clone(&cancel);
    let app_bg = app.clone();
    let res = tokio::task::spawn_blocking(move || {
        apply_publish_changes(
            &root,
            &out_dir,
            &site,
            &cache_snapshot,
            &actions,
            &cancel_bg,
            |ev| {
                let _ = app_bg.emit("publish://progress", &ev);
            },
        )
    })
    .await
    .map_err(|e| VaultError::Io(e.to_string()))?;

    *state
        .publish
        .running_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    res
}

#[tauri::command]
pub fn publish_cancel(state: Session) {
    if let Some(flag) = state
        .publish
        .running_cancel
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        flag.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn publish_compare_file(
    state: Session,
    site_id: Option<String>,
    path: String,
) -> Result<CompareResult, VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, _, _, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
        crate::publish::compare_published_file(&root, &out_dir, &path)
    })
    .await
}

#[tauri::command]
pub async fn publish_restore_file(
    state: Session,
    site_id: Option<String>,
    path: String,
) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        let (root, _, _, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
        let bytes = read_snapshot(&out_dir, &path, MAX_PUBLISH_FILE_SIZE)?;
        let stamp = super::helpers::VaultStamp::capture(&state);
        record_write(&state, &path);
        let rel_clone = path.clone();
        run_mutation(&state, move || {
            crate::security::ensure_parent_dirs(&root, &rel_clone)?;
            let abs = crate::resolve_in_vault(&root, &rel_clone)?;
            if abs.exists() {
                fsio::write_file_binary_at(&root, &rel_clone, &bytes)
            } else {
                fsio::atomic_write_bytes(&abs, &bytes)
            }
        })?;
        if let Some(stamp) = &stamp {
            reindex_written(&state, stamp, &path);
        }
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn publish_start_preview(
    state: Session,
    site_id: Option<String>,
) -> Result<PreviewStatus, VaultError> {
    let (_, _, site, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
    {
        let guard = state
            .publish
            .preview
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(h) = guard.as_ref() {
            if h.site_id == site.id && h.output_dir == out_dir {
                return Ok(h.status());
            }
        }
    }
    if let Some(old) = state
        .publish
        .preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        old.stop();
    }
    let handle = start_preview(site.id, out_dir).await?;
    let status = handle.status();
    *state
        .publish
        .preview
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(handle);
    Ok(status)
}

#[tauri::command]
pub fn publish_stop_preview(state: Session) -> PreviewStatus {
    if let Some(old) = state
        .publish
        .preview
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
    {
        old.stop();
    }
    PreviewStatus::stopped()
}

#[tauri::command]
pub fn publish_preview_status(state: Session) -> PreviewStatus {
    preview_status_of(&state)
}

#[tauri::command]
pub async fn publish_open_preview(
    app: AppHandle,
    state: Session,
    site_id: Option<String>,
    path: Option<String>,
) -> Result<String, VaultError> {
    let status = publish_start_preview(state.clone(), site_id.clone()).await?;
    let base = status
        .url
        .ok_or_else(|| VaultError::Io("preview server has no URL".into()))?;
    let (_, _, site, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
    let suffix = match path {
        Some(rel) if !rel.trim().is_empty() => {
            let manifest = crate::publish::load_manifest(&out_dir, &site.id);
            let page_rel = manifest
                .files
                .get(&rel)
                .map(|e| e.output_rel.clone())
                .unwrap_or_else(|| {
                    if rel.to_ascii_lowercase().ends_with(".md") {
                        format!("{}.html", rel.strip_suffix(".md").unwrap_or(&rel))
                    } else {
                        rel
                    }
                });
            format!("/{}", page_rel.trim_start_matches('/'))
        }
        _ => String::new(),
    };
    let full_url = format!("{base}{suffix}");
    app.opener()
        .open_url(&full_url, None::<&str>)
        .map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(full_url)
}

#[tauri::command]
pub fn publish_open_output_folder(
    app: AppHandle,
    state: Session,
    site_id: Option<String>,
) -> Result<(), VaultError> {
    let (_, _, _, out_dir) = resolve_site_and_dir(&state, site_id.as_deref())?;
    app.opener()
        .open_path(out_dir.to_string_lossy().to_string(), None::<&str>)
        .map_err(|e| VaultError::Io(e.to_string()))
}
