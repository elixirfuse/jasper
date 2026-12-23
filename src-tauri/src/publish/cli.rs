//! CLI execution helpers for `publish:*` verbs (`publish:site`, `publish:status`,
//! `publish:list`, `publish:add`, `publish:remove`, `publish:open`).

use crate::session::VaultSession;
use std::path::PathBuf;

use jasper_core::link_resolver::strip_link_suffix;
use tauri::{AppHandle, Runtime};
use tauri_plugin_opener::OpenerExt;

use crate::cli::ops::VaultOp;
use crate::publish::generator::encode_url_path;
use crate::publish::{
    apply_publish_changes, load_manifest, load_publish_config, scan_changes, start_preview,
    validate_output_dir, ChangeAction, PublishRun, PublishSite,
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

fn start_cli_run(state: &VaultSession) -> Result<PublishRun<'_>, VaultError> {
    let run = state.publish.start_run();
    run.ok_or_else(|| VaultError::InvalidPath("A publish is already running.".into()))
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
            let run = start_cli_run(state)?;
            state.publish.build(&root, &site.id, |site| {
                if *changed {
                    let scan = scan_changes(&root, &out_dir, site, &cache)?;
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
                        site,
                        &actions,
                        &run.cancel,
                        |_| {},
                    )?;
                    return Ok(format!(
                        "Published {} file(s), {} failed.",
                        summary.published,
                        summary.failed.len()
                    ));
                }
                let target = resolve_arg_path(&cache, file.as_deref(), path.as_deref())?;
                let actions = [ChangeAction {
                    path: target.clone(),
                    action: "publish".into(),
                }];
                let summary =
                    apply_publish_changes(&root, &out_dir, site, &actions, &run.cancel, |_| {})?;
                if !summary.failed.is_empty() {
                    return Err(VaultError::Io(format!("Failed to publish: {target}")));
                }
                Ok(format!("Published: {target}"))
            })
        }
        VaultOp::PublishRemove { file, path } => {
            let run = start_cli_run(state)?;
            state.publish.build(&root, &site.id, |site| {
                let manifest = load_manifest(&out_dir, &site.id)?;
                let published: Vec<&str> = manifest.files.keys().map(String::as_str).collect();
                let target = published_target(&published, file.as_deref(), path.as_deref())?;
                let actions = [ChangeAction {
                    path: target.clone(),
                    action: "delete".into(),
                }];
                apply_publish_changes(&root, &out_dir, site, &actions, &run.cancel, |_| {})?;
                Ok(format!("Unpublished: {target}"))
            })
        }
        VaultOp::PublishOpen { file, path } => {
            let cache = cache_snapshot(state, &root);
            let manifest = load_manifest(&out_dir, &site.id)?;
            let suffix = if file.is_some() || path.is_some() {
                let target = resolve_arg_path(&cache, file.as_deref(), path.as_deref())?;
                let entry = manifest.files.get(&target).ok_or_else(|| {
                    VaultError::InvalidPath(format!("File is not published: {target}"))
                })?;
                format!(
                    "/{}",
                    encode_url_path(entry.output_rel.trim_start_matches('/'))
                )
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

/// The published file that `file=` or `path=` names. Looked up in the manifest,
/// not the vault: a note deleted from the vault can still be online, and a name
/// that is not published must not be reported as unpublished.
fn published_target(
    published: &[&str],
    file: Option<&str>,
    path: Option<&str>,
) -> Result<String, VaultError> {
    let named = |s: &&str| !s.trim().is_empty();
    let (name, found) = if let Some(p) = path.filter(named) {
        let p = p.trim().replace('\\', "/");
        let found = published.contains(&p.as_str()).then(|| p.clone());
        (p, found)
    } else if let Some(f) = file.filter(named) {
        let f = f.trim();
        // `resolve_target` cuts a name at `#`, `^` and `|`: `C# notes` would
        // take `C.md` offline. Such a name has to match as it is.
        let found = if strip_link_suffix(f) == f {
            crate::metadata::resolve_target(f, published)
        } else {
            let is_named = |p: &&&str| {
                let base = p.rsplit('/').next().unwrap_or(p);
                [**p, base]
                    .iter()
                    .any(|n| *n == f || n.strip_suffix(".md") == Some(f))
            };
            published.iter().find(is_named).map(|p| (*p).to_owned())
        };
        (f.to_owned(), found)
    } else {
        return Err(VaultError::InvalidPath("needs file= or path=".into()));
    };
    found.ok_or_else(|| VaultError::InvalidPath(format!("File is not published: {name}")))
}

#[cfg(test)]
mod tests {
    use super::published_target;

    #[test]
    fn publish_remove_takes_only_what_is_published() {
        let published = ["Notes/Old.md", "pics/a.png"];
        let find = |file, path| published_target(&published, file, path);
        // Works without the vault, so also for a note deleted from it.
        assert_eq!(find(Some("Old"), None).unwrap(), "Notes/Old.md");
        assert_eq!(find(Some("a.png"), None).unwrap(), "pics/a.png");
        assert_eq!(find(None, Some("Notes\\Old.md")).unwrap(), "Notes/Old.md");
        for (file, path) in [(Some("Odl"), None), (None, Some("Old.md")), (None, None)] {
            assert!(find(file, path).is_err(), "{file:?} {path:?}");
        }
        // Never the note whose name is the part before a `#`.
        let published = ["C.md", "Notes/D# minor.md"];
        assert!(published_target(&published, Some("C# notes"), None).is_err());
        let sharp = published_target(&published, Some("D# minor"), None);
        assert_eq!(sharp.unwrap(), "Notes/D# minor.md");
    }
}
