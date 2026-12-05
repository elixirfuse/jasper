use std::path::PathBuf;
use tauri::{AppHandle, State};

use super::super::helpers::{
    flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace, now_ms, open_vault_root,
};
use super::helpers::prepare_new_vault_dir;
use super::helpers::teardown_current_vault;
use super::types::{AddVaultResult, VaultRegistryView};
use crate::{
    config, delete_window_state, fsio, new_vault_id, save_global, AppState, FileNode,
    SettingsError, VaultError,
};

/// Legacy open-by-path command. Kept for back-compat.
///
/// Registers (or dedups) `path` and sets `active_vault_id` exactly like
/// [`open_vault`] — not just `vault_root` — so the two fields stay in sync.
/// A prior version only set `vault_root`, which left `active_vault_id` at
/// whatever it was before (often `None`); [`close_vault`]'s entire cleanup
/// body is gated on `active_vault_id` being `Some`, so that desync made
/// `close_vault` silently no-op (no flush, no watcher/mutator teardown) after
/// this legacy path was used.
///
/// When a different vault is already open, the previous vault's state is
/// flushed before switching (#27).
#[tauri::command]
pub fn set_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    // #27: Tear down any already-open vault before switching.
    teardown_current_vault(&state, &app);

    let (canonical, tree, case_insensitive) = open_vault_root(&path, &state, &app)?;
    let canon_str = canonical.to_string_lossy().into_owned();
    let id = {
        let mut cfg = state.config.lock().unwrap();
        let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[set_vault] persist failed: {e:?}");
        }
        id
    };
    // Publish the identity in one atomic swap now that the data fields are warm
    // (#12). The fresh session token invalidates any jasper-vault:// URL minted
    // under a previous vault.
    state.publish_identity(crate::VaultIdentity {
        root: canonical,
        token: crate::new_session_token(),
        id,
        case_insensitive,
    });
    Ok(tree)
}

/// Register a vault directory. Dedups by canonical path.
///
/// #43: Refuses nested vaults — a vault inside another vault (or containing one)
/// would cause overlapping watcher scopes and `.jasper/` directories indexed as
/// content.
#[tauri::command]
pub fn add_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<AddVaultResult, SettingsError> {
    let canonical = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| SettingsError::Io(e.to_string()))?;
    if !canonical.is_dir() {
        return Err(SettingsError::Io("not a directory".into()));
    }
    if let Some(install_dir) = super::helpers::app_install_dir() {
        if super::helpers::is_inside_dir(&canonical, &install_dir) {
            return Err(SettingsError::Io(
                "cannot register a vault inside the application installation folder".into(),
            ));
        }
    }
    let canon_str = canonical.to_string_lossy().into_owned();

    let mut cfg = state.config.lock().unwrap();
    // #43: Check for nesting — iterate existing entries and reject if the new
    // path is an ancestor or descendant of any registered vault.
    for entry in cfg.vaults.values() {
        let existing = PathBuf::from(&entry.path);
        if canonical.starts_with(&existing) || existing.starts_with(&canonical) {
            return Err(SettingsError::Io(format!(
                "cannot register a vault nested inside another vault: {:?} and {:?}",
                canon_str, entry.path
            )));
        }
    }
    let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
    save_global(&app, &cfg)?;
    Ok(AddVaultResult {
        id,
        path: canon_str,
    })
}

/// Create a brand-new vault: make a fresh directory `name` under `parent`, seed
/// a Welcome note, register it, and open it. The counterpart to [`add_vault`],
/// which only registers an *existing* directory.
#[tauri::command]
pub fn create_vault(
    parent: String,
    name: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    // Snapshot existing paths under the lock, then drop it before touching the
    // filesystem (never hold the config guard across fs/open work).
    let existing: Vec<String> = {
        let cfg = state.config.lock().unwrap();
        cfg.vaults.values().map(|e| e.path.clone()).collect()
    };
    let child = prepare_new_vault_dir(&parent, &name, existing.iter().map(String::as_str))?;
    let canon_str = child.to_string_lossy().into_owned();

    // Same open sequence as open_vault: teardown any current vault, open the new
    // root, flag+persist, publish identity LAST once data is warm (#12).
    teardown_current_vault(&state, &app);
    let (canonical, tree, case_insensitive) = open_vault_root(&canon_str, &state, &app)?;
    let id = {
        let mut cfg = state.config.lock().unwrap();
        let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[create_vault] persist failed: {e:?}");
        }
        id
    };
    state.publish_identity(crate::VaultIdentity {
        root: canonical,
        token: crate::new_session_token(),
        id,
        case_insensitive,
    });
    Ok(tree)
}

/// Remove a vault from the registry by id.
#[tauri::command]
pub fn remove_vault(
    id: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<bool, SettingsError> {
    let removed = {
        let mut cfg = state.config.lock().unwrap();
        let r = config::remove_vault_id(&mut cfg, &id);
        if r {
            save_global(&app, &cfg)?;
        }
        r
    };
    if removed {
        let _ = delete_window_state(&app, &id);
    }
    Ok(removed)
}

/// List all registered vaults.
#[tauri::command]
pub fn list_vaults(state: State<AppState>) -> Vec<VaultRegistryView> {
    state
        .config
        .lock()
        .unwrap()
        .vaults
        .iter()
        .map(VaultRegistryView::from)
        .collect()
}

/// Open a vault by id (preferred) or path.
///
/// When a different vault is already open, the previous vault's state is
/// flushed (config/hotkeys/workspace) and its registry `open` flag cleared
/// before switching — preventing data loss and stuck-open entries that block
/// removal. Reopening the *same* vault is a no-op that just returns a fresh
/// tree read without respawning the watcher/mutator or rotating the session
/// token (which would invalidate every media URL the frontend is displaying).
#[tauri::command]
pub fn open_vault(
    id_or_path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let (id, canon_str) = {
        let cfg = state.config.lock().unwrap();
        match config::resolve_vault(&cfg, &id_or_path) {
            Some((id, entry)) => (id, entry.path),
            None => return Err(VaultError::NotFound),
        }
    };

    // #42: Reopening the same vault is a no-op — just return a fresh tree.
    if state.active_vault_id().as_deref() == Some(id.as_str()) {
        if let Some(root) = state.vault_root() {
            let tree = fsio::read_tree(&root)?;
            return Ok(tree);
        }
    }

    // #27: If a different vault is already open, tear it down first so its
    // unsaved state is flushed and its registry `open` flag is cleared.
    teardown_current_vault(&state, &app);

    let (canonical, tree, case_insensitive) = open_vault_root(&canon_str, &state, &app)?;

    {
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[open_vault] persist failed: {e:?}");
        }
    }
    // Publish identity last, once data is warm and the registry is persisted (#12).
    state.publish_identity(crate::VaultIdentity {
        root: canonical,
        token: crate::new_session_token(),
        id,
        case_insensitive,
    });
    Ok(tree)
}

/// Close the currently-open vault.
///
/// Flushes config, hotkeys, and workspace before tearing down state. If any
/// flush fails, the error is surfaced to the frontend and the vault stays open
/// (state is NOT cleared) — the user can resolve the issue (e.g. free disk
/// space) and retry instead of silently losing their workspace layout.
#[tauri::command]
pub fn close_vault(state: State<AppState>, app: AppHandle) -> Result<(), SettingsError> {
    let id = state.active_vault_id();
    let Some(_id) = id else {
        return Ok(()); // no vault open — nothing to do
    };

    // Flush everything before tearing down. Collect failures.
    let mut errors: Vec<String> = Vec::new();
    if let Err(e) = flush_vault_config(&state) {
        errors.push(format!("config: {e}"));
    }
    if let Err(e) = flush_hotkeys(&state) {
        errors.push(format!("hotkeys: {e}"));
    }
    if let Err(e) = flush_workspace(&state) {
        errors.push(format!("workspace: {e}"));
    }
    if let Err(e) = flush_types_config(&state) {
        errors.push(format!("types config: {e}"));
    }

    if !errors.is_empty() {
        return Err(SettingsError::Io(format!(
            "flush failed — vault still open: {}",
            errors.join("; ")
        )));
    }

    // All flushes succeeded — safe to tear down.
    teardown_current_vault(&state, &app);
    Ok(())
}
