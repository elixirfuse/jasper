use crate::session::Session;
use std::path::PathBuf;
use tauri::{AppHandle, State};

use super::super::helpers::{
    flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace, now_ms, open_vault_root,
};
use super::helpers::{
    check_vault_nesting, inspect_vault_target_dir, prepare_new_vault_dir_with_mode,
    resolve_vault_target_child, teardown_current_vault,
};
use super::types::{AddVaultResult, CreateVaultMode, VaultRegistryView, VaultTargetInfo};
use crate::{
    config, delete_window_state, fsio, new_vault_id, save_global, vault_copy, AppState, FileNode,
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
    state: Session,
    app_state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    // One vault, one window (see `open_vault`).
    if let Ok(canon) = PathBuf::from(&path).canonicalize() {
        let elsewhere = app_state
            .all_sessions()
            .iter()
            .any(|s| s.label != state.label && s.vault_root().as_deref() == Some(canon.as_path()));
        if elsewhere {
            return Err(VaultError::AlreadyExists);
        }
    }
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
            // Explicitly opening a folder as a vault makes it permanent.
            entry.temporary = false;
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
    // With the identity published, sync can start for this vault.
    crate::commands::sync::start(&state, &app);
    crate::commands::startup::promote_starter_window_inner(&app);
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
    state: Session,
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
    // path is an ancestor or descendant of any registered vault (allowing exact
    // same path so re-adding an already-registered vault dedups cleanly).
    // Temporary "open file from outside the vault" entries are excluded: they
    // are torn down on the next switch and must not block a real registration.
    check_vault_nesting(
        &canonical,
        cfg.vaults
            .values()
            .filter(|e| !e.temporary)
            .map(|e| e.path.as_str()),
        true,
    )
    .map_err(SettingsError::Io)?;
    let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
    // "Open folder as vault" on the current temporary vault's folder promotes
    // it to a permanent entry (and resumes normal `.jasper/` persistence).
    if let Some(entry) = cfg.vaults.get_mut(&id) {
        entry.temporary = false;
    }
    save_global(&app, &cfg)?;
    Ok(AddVaultResult {
        id,
        path: canon_str,
    })
}

/// Inspect a proposed `<parent>/<name>` vault target so the UI can explain
/// existing-directory conflicts (empty, Jasper vault, Obsidian vault, or plain
/// folder) and offer safe recovery options.
#[tauri::command]
pub fn inspect_vault_target(
    parent: String,
    name: String,
    state: Session,
) -> Result<VaultTargetInfo, VaultError> {
    let existing: Vec<String> = {
        let cfg = state.config.lock().unwrap();
        cfg.vaults
            .values()
            .filter(|e| !e.temporary)
            .map(|e| e.path.clone())
            .collect()
    };
    inspect_vault_target_dir(&parent, &name, existing.iter().map(String::as_str))
}

/// Create a brand-new vault: make a fresh directory `name` under `parent`, seed
/// a Welcome note, register it, and open it. The counterpart to [`add_vault`],
/// which only registers an *existing* directory.
///
/// `copy_from` (a registry id, never a raw path) + `copy` optionally seed the
/// new vault's `.jasper/` from an existing vault (see [`crate::vault_copy`]).
/// The copy is PLANNED (validated, capped) before the directory is created so
/// a bad source fails without leaving a half-made vault behind.
#[tauri::command]
pub fn create_vault(
    parent: String,
    name: String,
    copy_from: Option<String>,
    copy: Option<vault_copy::CopyCategories>,
    mode: Option<CreateVaultMode>,
    state: Session,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let mode = mode.unwrap_or_default();
    if mode == CreateVaultMode::Overwrite {
        let target = resolve_vault_target_child(&parent, &name)?;
        if state.vault_root().is_some_and(|r| r == target) {
            return Err(VaultError::InvalidPath(
                "cannot overwrite the currently open vault".into(),
            ));
        }
    }
    // Snapshot existing paths (and resolve the copy source by id) under the
    // lock, then drop it before touching the filesystem (never hold the config
    // guard across fs/open work).
    let (existing, copy_src): (Vec<String>, Option<PathBuf>) = {
        let cfg = state.config.lock().unwrap();
        let existing = cfg
            .vaults
            .values()
            .filter(|e| !e.temporary)
            .map(|e| e.path.clone())
            .collect();
        let src = match copy_from.as_deref().filter(|s| !s.is_empty()) {
            Some(id) => Some(vault_copy::resolve_copy_source(&cfg, id)?),
            None => None,
        };
        (existing, src)
    };
    let cats = copy.unwrap_or_default();
    let plan = match &copy_src {
        Some(src) => {
            // Copying from the open vault: flush its in-memory config first so
            // the copy reflects the user's latest settings, not the last save.
            if state.vault_root().is_some_and(|r| &r == src) {
                let _ = flush_vault_config(&state);
                let _ = flush_hotkeys(&state);
                let _ = flush_types_config(&state);
            }
            Some(vault_copy::plan_copy(
                src,
                &cats,
                &vault_copy::DEFAULT_LIMITS,
            )?)
        }
        None => None,
    };
    let child =
        prepare_new_vault_dir_with_mode(&parent, &name, existing.iter().map(String::as_str), mode)?;
    let canon_str = child.to_string_lossy().into_owned();
    if let Some(plan) = &plan {
        // Best-effort: the vault already exists, so a copy failure is logged
        // rather than failing creation (a retry would hit AlreadyExists).
        match vault_copy::execute_copy(plan, &child, &vault_copy::DEFAULT_LIMITS) {
            Ok(r) if !r.skipped.is_empty() => {
                eprintln!("[create_vault] copy skipped: {:?}", r.skipped)
            }
            Ok(_) => {}
            Err(e) => eprintln!("[create_vault] settings copy failed: {e:?}"),
        }
    }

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
    // With the identity published, sync can start for this vault.
    crate::commands::sync::start(&state, &app);
    crate::commands::startup::promote_starter_window_inner(&app);
    Ok(tree)
}

/// Remove a vault from the registry by id.
#[tauri::command]
pub fn remove_vault(id: String, state: Session, app: AppHandle) -> Result<bool, SettingsError> {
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
        crate::commands::startup::delete_snapshot(&app, &id);
        crate::commands::sync::forget(&app, &id);
    }
    Ok(removed)
}

/// List all registered vaults.
#[tauri::command]
pub fn list_vaults(state: Session) -> Vec<VaultRegistryView> {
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
    state: Session,
    app_state: State<AppState>,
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

    // One vault, one window: a second session on the same folder would run a
    // second watcher and mutation worker against it. Focus the window that
    // has it and report AlreadyExists so the caller keeps its own vault.
    if crate::commands::window::focus_vault_window(&app, &app_state, &id).is_some() {
        return Err(VaultError::AlreadyExists);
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
    // (The metadata index is still building in the background at this point;
    // it is not security-relevant and readers serve partial results.)
    let snapshot_id = id.clone();
    state.publish_identity(crate::VaultIdentity {
        root: canonical,
        token: crate::new_session_token(),
        id,
        case_insensitive,
    });
    // Per-device pre-paint cache for the next cold start (best-effort).
    crate::commands::startup::write_on_open(&app, &state, &snapshot_id, &tree);
    // With the identity published, sync can start for this vault.
    crate::commands::sync::start(&state, &app);
    crate::commands::startup::promote_starter_window_inner(&app);
    Ok(tree)
}

/// Close the currently-open vault.
///
/// Flushes config, hotkeys, and workspace before tearing down state. If any
/// flush fails, the error is surfaced to the frontend and the vault stays open
/// (state is NOT cleared) — the user can resolve the issue (e.g. free disk
/// space) and retry instead of silently losing their workspace layout.
#[tauri::command]
pub fn close_vault(state: Session, app: AppHandle) -> Result<(), SettingsError> {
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
