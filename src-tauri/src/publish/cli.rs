//! CLI execution helpers for `publish:*` verbs (`publish:site`, `publish:status`,
//! `publish:list`, `publish:add`, `publish:remove`, `publish:open`).

use crate::session::VaultSession;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use tauri::{AppHandle, Runtime};
use tauri_plugin_opener::OpenerExt;

use crate::cli::ops::VaultOp;
use crate::publish::{
    apply_publish_changes, load_manifest, load_publish_config, scan_changes, start_preview,
    validate_output_dir, ChangeAction, PublishSite,
};
use crate::{MetadataCache, VaultError};

fn resolve_cli_site(state: &VaultSession) -> Result<(PathBuf, PublishSite, PathBuf), VaultError> {
    let root = state.vault_root().ok_or(VaultError::NoVault)?;
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    let cfg = load_publish_config(&root);
    let site_id = cfg
        .active_site_id
        .clone()
        .ok_or_else(|| VaultError::InvalidPath("No publish site configured.".into()))?;
    let site = cfg
        .sites
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| VaultError::InvalidPath("No publish site configured.".into()))?;
    let raw_out = {
        let g = state.config.lock().unwrap_or_else(|e| e.into_inner());
        g.publish_targets
            .get(&vault_id)
            .and_then(|m| m.get(&site.id))
            .cloned()
    }
    .ok_or_else(|| {
        VaultError::InvalidPath("No output folder configured for publish site.".into())
    })?;
    let out_dir = validate_output_dir(&root, &PathBuf::from(raw_out))?;
    Ok((root, site, out_dir))
}

fn cache_snapshot(state: &VaultSession, root: &std::path::Path) -> MetadataCache {
    let guard = state.cache.read().unwrap_or_else(|e| e.into_inner());
    if !guard.files.is_empty() {
        return guard.clone();
    }
    drop(guard);
    MetadataCache::build(root).unwrap_or_default()
}

pub fn execute_publish_op<R: Runtime>(
    app: &AppHandle<R>,
    state: &VaultSession,
    op: &VaultOp,
) -> Result<String, VaultError> {
    let (root, site, out_dir) = resolve_cli_site(state)?;
    match op {
        VaultOp::PublishSite => {
            let preview_url = state
                .publish
                .preview
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|h| h.site_id == site.id)
                .map(|h| h.url());
            let mut lines = vec![
                format!("slug\t{}", site.slug),
                format!("name\t{}", site.name),
                format!("output\t{}", out_dir.display()),
            ];
            if !site.base_url.is_empty() {
                lines.push(format!("url\t{}", site.base_url));
            }
            if let Some(u) = preview_url {
                lines.push(format!("preview\t{u}"));
            }
            Ok(lines.join("\n"))
        }
        VaultOp::PublishStatus {
            new,
            changed,
            deleted,
            total,
        } => {
            let cache = cache_snapshot(state, &root);
            let scan = scan_changes(&root, &out_dir, &site, &cache)?;
            let filtered: Vec<_> = scan
                .items
                .into_iter()
                .filter(|item| {
                    if *new {
                        item.status == "new"
                    } else if *changed {
                        item.status == "changed"
                    } else if *deleted {
                        item.status == "deleted"
                    } else {
                        item.status != "to-delete"
                    }
                })
                .collect();
            if *total {
                return Ok(filtered.len().to_string());
            }
            if filtered.is_empty() {
                return Ok("No changes.".to_owned());
            }
            Ok(filtered
                .into_iter()
                .map(|i| format!("{}\t{}", i.status, i.path))
                .collect::<Vec<_>>()
                .join("\n"))
        }
        VaultOp::PublishList { total } => {
            let manifest = load_manifest(&out_dir, &site.id)?;
            if *total {
                return Ok(manifest.files.len().to_string());
            }
            let mut paths: Vec<String> = manifest.files.keys().cloned().collect();
            paths.sort();
            Ok(paths.join("\n"))
        }
        VaultOp::PublishAdd {
            file,
            path,
            changed,
        } => {
            let cache = cache_snapshot(state, &root);
            let cancel = AtomicBool::new(false);
            if *changed {
                let scan = scan_changes(&root, &out_dir, &site, &cache)?;
                let actions: Vec<ChangeAction> = scan
                    .items
                    .into_iter()
                    .filter(|i| i.status == "new" || i.status == "changed")
                    .map(|i| ChangeAction {
                        path: i.path,
                        action: "publish".into(),
                    })
                    .collect();
                if actions.is_empty() {
                    return Ok("No changes to publish.".to_owned());
                }
                let summary = apply_publish_changes(
                    &root,
                    &out_dir,
                    &site,
                    &cache,
                    &actions,
                    &cancel,
                    |_| {},
                )?;
                return Ok(format!(
                    "Published {} file(s), {} failed.",
                    summary.published,
                    summary.failed.len()
                ));
            }
            let target = resolve_arg_path(&cache, file.as_deref(), path.as_deref())?;
            let summary = apply_publish_changes(
                &root,
                &out_dir,
                &site,
                &cache,
                &[ChangeAction {
                    path: target.clone(),
                    action: "publish".into(),
                }],
                &cancel,
                |_| {},
            )?;
            if !summary.failed.is_empty() {
                return Err(VaultError::Io(format!("Failed to publish: {target}")));
            }
            Ok(format!("Published: {target}"))
        }
        VaultOp::PublishRemove { file, path } => {
            let cache = cache_snapshot(state, &root);
            let target = resolve_arg_path(&cache, file.as_deref(), path.as_deref())?;
            let cancel = AtomicBool::new(false);
            apply_publish_changes(
                &root,
                &out_dir,
                &site,
                &cache,
                &[ChangeAction {
                    path: target.clone(),
                    action: "delete".into(),
                }],
                &cancel,
                |_| {},
            )?;
            Ok(format!("Unpublished: {target}"))
        }
        VaultOp::PublishOpen { file, path } => {
            let cache = cache_snapshot(state, &root);
            let manifest = load_manifest(&out_dir, &site.id)?;
            let suffix = if file.is_some() || path.is_some() {
                let target = resolve_arg_path(&cache, file.as_deref(), path.as_deref())?;
                let entry = manifest.files.get(&target).ok_or_else(|| {
                    VaultError::InvalidPath(format!("File is not published: {target}"))
                })?;
                format!("/{}", entry.output_rel.trim_start_matches('/'))
            } else {
                String::new()
            };

            let base_url = {
                let existing = state
                    .publish
                    .preview
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .as_ref()
                    .filter(|h| h.site_id == site.id && h.output_dir == out_dir)
                    .map(|h| h.url());
                match existing {
                    Some(u) => u,
                    None => {
                        let handle = tauri::async_runtime::block_on(start_preview(
                            site.id.clone(),
                            out_dir.clone(),
                        ))?;
                        let u = handle.url();
                        *state
                            .publish
                            .preview
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = Some(handle);
                        u
                    }
                }
            };
            let full = format!("{base_url}{suffix}");
            let _ = app.opener().open_url(&full, None::<&str>);
            Ok(full)
        }
        _ => Err(VaultError::InvalidPath(
            "unsupported publish command".into(),
        )),
    }
}

fn resolve_arg_path(
    cache: &MetadataCache,
    file: Option<&str>,
    path: Option<&str>,
) -> Result<String, VaultError> {
    if let Some(p) = path.filter(|s| !s.trim().is_empty()) {
        return Ok(p.trim().replace('\\', "/"));
    }
    if let Some(name) = file.filter(|s| !s.trim().is_empty()) {
        let paths: Vec<&str> = cache.files.keys().map(String::as_str).collect();
        if let Some(found) = crate::metadata::resolve_target(name.trim(), &paths) {
            return Ok(found);
        }
        return Ok(name.trim().to_owned());
    }
    Err(VaultError::InvalidPath("needs file= or path=".into()))
}
