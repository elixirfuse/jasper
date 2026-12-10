//! Tauri commands for CSS snippets (see `crate::snippets` for the security
//! model). Every enable/trust change emits `vault://snippets-changed` so all
//! windows (main + floating pop-outs) re-apply from the same source of truth.

use crate::session::Session;
use std::collections::BTreeSet;

use serde::Serialize;
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use super::helpers::with_root;
use crate::snippets::{
    load_enabled, read_snippet, save_enabled, scan_snippets, snippets_dir, valid_snippet_name,
};
use crate::{save_global, GlobalConfig, VaultError};

#[derive(Debug, Serialize)]
pub struct SnippetView {
    pub name: String,
    pub size: u64,
    /// Enabled in the synced `.jasper/snippets.json`.
    pub enabled: bool,
    /// Opted in on THIS device (per-device `jasper.json`). Applied only when
    /// both `enabled` and `trusted`.
    pub trusted: bool,
}

fn trusted_set(cfg: &GlobalConfig, vault_id: Option<&str>) -> BTreeSet<String> {
    vault_id
        .and_then(|v| cfg.trusted_snippets.get(v))
        .cloned()
        .unwrap_or_default()
}

#[tauri::command]
pub fn list_css_snippets(state: Session) -> Result<Vec<SnippetView>, VaultError> {
    let trusted = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        trusted_set(&cfg, state.active_vault_id().as_deref())
    };
    with_root(&state, |root| {
        let enabled: BTreeSet<String> = load_enabled(root).into_iter().collect();
        Ok(scan_snippets(root)
            .into_iter()
            .map(|s| SnippetView {
                enabled: enabled.contains(&s.name),
                trusted: trusted.contains(&s.name),
                name: s.name,
                size: s.size,
            })
            .collect())
    })
}

/// CSS for one snippet. Fail-closed: refused unless the snippet is both
/// enabled (synced) and trusted on this device, so the frontend cannot be
/// tricked into injecting a synced-but-unapproved snippet.
#[tauri::command]
pub fn read_css_snippet(state: Session, name: String) -> Result<String, VaultError> {
    let trusted = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        trusted_set(&cfg, state.active_vault_id().as_deref())
    };
    with_root(&state, |root| {
        if !trusted.contains(&name) || !load_enabled(root).contains(&name) {
            return Err(VaultError::InvalidPath(format!(
                "snippet {name} is not enabled and trusted on this device"
            )));
        }
        read_snippet(root, &name)
    })
}

/// Toggle a snippet. Turning it on is the explicit per-device opt-in, so it
/// also records trust; turning it off leaves trust in place (re-enabling a
/// snippet you already approved on this device needs no second prompt).
#[tauri::command]
pub fn set_css_snippet_enabled(
    app: AppHandle,
    state: Session,
    name: String,
    enabled: bool,
) -> Result<(), VaultError> {
    if !valid_snippet_name(&name) {
        return Err(VaultError::InvalidPath(format!(
            "invalid snippet name: {name}"
        )));
    }
    let vault_id = state.active_vault_id().ok_or(VaultError::NoVault)?;
    with_root(&state, |root| {
        let mut list = load_enabled(root);
        list.retain(|n| n != &name);
        if enabled {
            list.push(name.clone());
        }
        save_enabled(root, &list).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    if enabled {
        let snapshot = {
            let mut cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.trusted_snippets
                .entry(vault_id)
                .or_default()
                .insert(name);
            cfg.clone()
        };
        save_global(&app, &snapshot).map_err(|e| VaultError::Io(e.to_string()))?;
    }
    let _ = crate::session::emit_to_session(&app, &state.label, "vault://snippets-changed", ());
    Ok(())
}

/// Open `.jasper/snippets/` in the OS file manager, creating it if absent.
#[tauri::command]
pub fn open_snippets_folder(app: AppHandle, state: Session) -> Result<(), VaultError> {
    with_root(&state, |root| {
        let dir = snippets_dir(root);
        std::fs::create_dir_all(&dir).map_err(|e| VaultError::Io(e.to_string()))?;
        app.opener()
            .open_path(dir.to_string_lossy().to_string(), None::<&str>)
            .map_err(|e| VaultError::Io(e.to_string()))
    })
}
