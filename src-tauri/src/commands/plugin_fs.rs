//! Native-picker outside-vault capability handle commands for plugins
//! (`jasper.fs.pickFile`, `jasper.fs.pickDirectory`). Rules live in
//! [`crate::plugin_fs_handles`].

use std::io::Write;
use std::path::PathBuf;

use jasper_core::security::single_line_display;
use serde::Serialize;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use super::helpers::blocking;
use super::plugin_exec::base64_decode;
use super::plugins::base64_encode;
use crate::plugin_fs_handles::{
    resolve_in_handle, FsHandleDescriptor, HandleKind, MAX_HANDLE_IO_BYTES, MAX_HANDLE_LIST_ENTRIES,
};
use crate::session::{Session, VaultSession};
use crate::VaultError;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleReadResponse {
    pub bytes_base64: String,
    pub text: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleListEntry {
    pub name: String,
    pub kind: &'static str,
    pub size: u64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandleListResponse {
    pub entries: Vec<HandleListEntry>,
    pub truncated: bool,
}

fn known_plugin_id(state: &VaultSession, claimed: Option<&str>) -> String {
    let Some(vault_id) = state.active_vault_id() else {
        return String::new();
    };
    let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
    claimed
        .filter(|id| {
            cfg.trusted_plugins
                .get(&vault_id)
                .is_some_and(|set| set.contains(*id))
        })
        .unwrap_or_default()
        .to_owned()
}

fn app_config_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok()
}

async fn confirm_write_access(
    app: &AppHandle,
    state: &VaultSession,
    plugin: &str,
    path_label: &str,
    kind: HandleKind,
) -> bool {
    let what = match kind {
        HandleKind::File => "file",
        HandleKind::Dir => "folder",
    };
    let plugin_disp = match single_line_display(plugin) {
        p if p.is_empty() => "unknown".to_owned(),
        p => p,
    };
    let msg = format!(
        "A plugin wants READ AND WRITE access to this {what} outside your vault.\n\n\
         Plugin: {plugin_disp}\nPath: {}\n\n\
         It will be able to change or overwrite files there until you revoke access or close the vault.",
        single_line_display(path_label)
    );
    let mut dialog = app
        .dialog()
        .message(msg)
        .title("Allow write access?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Allow Write".into(),
            "Cancel".into(),
        ));
    if let Some(win) = app.get_webview_window(&state.label) {
        dialog = dialog.parent(&win);
    }
    blocking(move || dialog.blocking_show()).await
}

async fn pick_handle(
    app: AppHandle,
    state: &VaultSession,
    plugin_id: Option<String>,
    title: Option<String>,
    writable: bool,
    kind: HandleKind,
    worker_token: Option<&str>,
) -> Result<Option<FsHandleDescriptor>, VaultError> {
    if state.active_vault_id().is_none() {
        return Err(VaultError::NoVault);
    }
    let worker = super::plugin_worker::resolve_worker_token(state, worker_token)?;
    if let Some(w) = &worker {
        let needed = if writable { "pick-write" } else { "pick-read" };
        if !w.allows_fs(needed) && !(needed == "pick-read" && w.allows_fs("pick-write")) {
            return Err(VaultError::InvalidPath(
                "file picker access is outside this worker plugin's declared fs permissions".into(),
            ));
        }
    }
    let plugin = match &worker {
        Some(w) => w.plugin_id.clone(),
        None => known_plugin_id(state, plugin_id.as_deref()),
    };
    let mut builder = app.dialog().file();
    if let Some(t) = title
        .as_deref()
        .map(single_line_display)
        .filter(|s| !s.is_empty())
    {
        builder = builder.set_title(t);
    }
    if let Some(win) = app.get_webview_window(&state.label) {
        builder = builder.set_parent(&win);
    }
    let picked = blocking(move || match kind {
        HandleKind::File => builder.blocking_pick_file(),
        HandleKind::Dir => builder.blocking_pick_folder(),
    })
    .await;
    let Some(file_path) = picked else {
        return Ok(None);
    };
    let raw = file_path
        .into_path()
        .map_err(|_| VaultError::InvalidPath("selected location is not a local path".into()))?;
    if writable && !confirm_write_access(&app, state, &plugin, &raw.to_string_lossy(), kind).await {
        return Ok(None);
    }
    let cfg_dir = app_config_dir(&app);
    let desc = state
        .plugin_fs()
        .mint(&plugin, &raw, kind, writable, cfg_dir.as_deref())?;
    Ok(Some(desc))
}

#[tauri::command]
pub async fn plugin_fs_pick_file(
    app: AppHandle,
    state: Session,
    plugin_id: Option<String>,
    title: Option<String>,
    writable: Option<bool>,
    worker_token: Option<String>,
) -> Result<Option<FsHandleDescriptor>, VaultError> {
    pick_handle(
        app,
        &state,
        plugin_id,
        title,
        writable.unwrap_or(false),
        HandleKind::File,
        worker_token.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn plugin_fs_pick_directory(
    app: AppHandle,
    state: Session,
    plugin_id: Option<String>,
    title: Option<String>,
    writable: Option<bool>,
    worker_token: Option<String>,
) -> Result<Option<FsHandleDescriptor>, VaultError> {
    pick_handle(
        app,
        &state,
        plugin_id,
        title,
        writable.unwrap_or(false),
        HandleKind::Dir,
        worker_token.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn plugin_fs_handle_read(
    state: Session,
    handle_id: String,
    rel_path: Option<String>,
    worker_token: Option<String>,
) -> Result<HandleReadResponse, VaultError> {
    blocking(move || {
        let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
        let entry = state
            .plugin_fs()
            .get(&handle_id)
            .ok_or_else(|| VaultError::InvalidPath("invalid or revoked file handle".into()))?;
        if let Some(w) = &worker {
            if entry.plugin_id != w.plugin_id {
                return Err(VaultError::InvalidPath(
                    "handle does not belong to this worker".into(),
                ));
            }
        }
        let target = resolve_in_handle(&entry, rel_path.as_deref(), false)?;
        let meta = std::fs::metadata(&target).map_err(|_| VaultError::NotFound)?;
        if !meta.is_file() {
            return Err(VaultError::InvalidPath("target is not a file".into()));
        }
        if meta.len() > MAX_HANDLE_IO_BYTES {
            return Err(VaultError::Io(format!(
                "file exceeds max size ({MAX_HANDLE_IO_BYTES} bytes)"
            )));
        }
        let bytes = std::fs::read(&target).map_err(|e| VaultError::Io(e.to_string()))?;
        Ok(HandleReadResponse {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            bytes_base64: base64_encode(&bytes),
        })
    })
    .await
}

#[tauri::command]
pub async fn plugin_fs_handle_write(
    state: Session,
    handle_id: String,
    rel_path: Option<String>,
    bytes_base64: String,
    worker_token: Option<String>,
) -> Result<(), VaultError> {
    blocking(move || {
        let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
        let entry = state
            .plugin_fs()
            .get(&handle_id)
            .ok_or_else(|| VaultError::InvalidPath("invalid or revoked file handle".into()))?;
        if let Some(w) = &worker {
            if entry.plugin_id != w.plugin_id || !w.allows_fs("pick-write") {
                return Err(VaultError::InvalidPath(
                    "write outside this worker plugin's fs permissions".into(),
                ));
            }
        }
        if !entry.writable {
            return Err(VaultError::InvalidPath("file handle is read-only".into()));
        }
        let bytes = base64_decode(&bytes_base64).map_err(VaultError::Io)?;
        if bytes.len() as u64 > MAX_HANDLE_IO_BYTES {
            return Err(VaultError::Io(format!(
                "write exceeds max size ({MAX_HANDLE_IO_BYTES} bytes)"
            )));
        }
        let target = resolve_in_handle(&entry, rel_path.as_deref(), true)?;
        let parent = target.parent().ok_or(VaultError::OutsideVault)?;
        let tmp = parent.join(format!(".jasper-plugin-{}", crate::fsio::tmp_suffix()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| VaultError::Io(e.to_string()))?;
        if let Err(e) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(VaultError::Io(e.to_string()));
        }
        drop(file);
        std::fs::rename(&tmp, &target)
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
            .map_err(|e| VaultError::Io(e.to_string()))
    })
    .await
}

#[tauri::command]
pub async fn plugin_fs_handle_list(
    state: Session,
    handle_id: String,
    rel_path: Option<String>,
    worker_token: Option<String>,
) -> Result<HandleListResponse, VaultError> {
    blocking(move || {
        let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
        let entry = state
            .plugin_fs()
            .get(&handle_id)
            .ok_or_else(|| VaultError::InvalidPath("invalid or revoked file handle".into()))?;
        if let Some(w) = &worker {
            if entry.plugin_id != w.plugin_id {
                return Err(VaultError::InvalidPath(
                    "handle does not belong to this worker".into(),
                ));
            }
        }
        if entry.kind != HandleKind::Dir {
            return Err(VaultError::InvalidPath(
                "cannot list a single-file handle".into(),
            ));
        }
        let target = resolve_in_handle(&entry, rel_path.as_deref(), false)?;
        let rd = std::fs::read_dir(&target).map_err(|e| VaultError::Io(e.to_string()))?;
        let mut entries = Vec::new();
        let mut truncated = false;
        for item in rd.flatten() {
            if entries.len() >= MAX_HANDLE_LIST_ENTRIES {
                truncated = true;
                break;
            }
            let Ok(ft) = item.file_type() else { continue };
            let kind = if ft.is_dir() {
                "folder"
            } else if ft.is_file() {
                "file"
            } else {
                continue; // skip symlinks and special files
            };
            let size = if kind == "file" {
                item.metadata().map(|m| m.len()).unwrap_or(0)
            } else {
                0
            };
            entries.push(HandleListEntry {
                name: item.file_name().to_string_lossy().into_owned(),
                kind,
                size,
            });
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(HandleListResponse { entries, truncated })
    })
    .await
}

#[tauri::command]
pub fn plugin_fs_handle_revoke(
    state: Session,
    handle_id: String,
    worker_token: Option<String>,
) -> Result<bool, VaultError> {
    let worker = super::plugin_worker::resolve_worker_token(&state, worker_token.as_deref())?;
    if let Some(w) = &worker {
        if let Some(entry) = state.plugin_fs().get(&handle_id) {
            if entry.plugin_id != w.plugin_id {
                return Err(VaultError::InvalidPath(
                    "handle does not belong to this worker".into(),
                ));
            }
        }
    }
    Ok(state.plugin_fs().revoke(&handle_id))
}
