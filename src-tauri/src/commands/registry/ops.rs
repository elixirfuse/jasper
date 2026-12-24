use crate::session::{OwnerSession, Session};
use std::path::PathBuf;
use tauri::AppHandle;

use super::super::helpers::{
    flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace, now_ms, open_vault_root,
};
use super::helpers::{
    check_vault_nesting, inspect_vault_target_dir, lifecycle, prepare_new_vault_dir_with_mode,
    resolve_vault_target_child, teardown_current_vault,
};
use super::switch::{switch_to, Claim, SwitchError};
use super::types::{
    registry_view, AddVaultResult, CreateVaultMode, VaultRegistryView, VaultTargetInfo,
};
use crate::{
    config, delete_window_state, fsio, new_vault_id, vault_copy, FileNode, SettingsError,
    VaultError, VaultIdentity,
};

/// The identity published as the LAST step of an open. The fresh session
/// token invalidates any `jasper-vault://` URL minted under a previous vault.
fn fresh_identity(root: PathBuf, id: String, case_insensitive: bool) -> VaultIdentity {
    VaultIdentity {
        root,
        token: crate::new_session_token(),
        id,
        case_insensitive,
    }
}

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
pub async fn set_vault(
    path: String,
    state: OwnerSession,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    lifecycle(&app, move |app, app_state| {
        // One vault, one window (see `open_vault`), claimed by canonical root:
        // the folder may not have a registry id yet.
        let claim_root = PathBuf::from(&path).canonicalize().ok();
        let tree = switch_to(
            app_state,
            &state,
            claim_root.as_deref().map(Claim::Root),
            // #27: Tear down any already-open vault before switching.
            || teardown_current_vault(&state, app),
            || {
                let (canonical, tree, case_insensitive) = open_vault_root(&path, &state, app)?;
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
                    id
                };
                if let Err(e) = crate::config::persist(app, &state.config) {
                    eprintln!("[set_vault] persist failed: {e:?}");
                }
                Ok((fresh_identity(canonical, id, case_insensitive), tree))
            },
        )?;
        // With the identity published, sync can start for this vault.
        crate::commands::sync::start(&state, app);
        Ok::<_, VaultError>(tree)
    })
    .await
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
    drop(cfg);
    crate::config::persist(&app, &state.config)?;
    Ok(AddVaultResult {
        id,
        path: canon_str,
    })
}

/// Inspect a proposed `<parent>/<name>` vault target so the UI can explain
/// existing-directory conflicts (empty, Jasper vault, Obsidian vault, or plain
/// folder) and offer safe recovery options.
#[tauri::command]
pub async fn inspect_vault_target(
    parent: String,
    name: String,
    state: Session,
) -> Result<VaultTargetInfo, VaultError> {
    crate::commands::helpers::blocking(move || {
        let existing: Vec<String> = {
            let cfg = state.config.lock().unwrap();
            cfg.vaults
                .values()
                .filter(|e| !e.temporary)
                .map(|e| e.path.clone())
                .collect()
        };
        inspect_vault_target_dir(&parent, &name, existing.iter().map(String::as_str))
    })
    .await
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
pub async fn create_vault(
    parent: String,
    name: String,
    copy_from: Option<String>,
    copy: Option<vault_copy::CopyCategories>,
    mode: Option<CreateVaultMode>,
    state: OwnerSession,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let mode = mode.unwrap_or_default();
    if mode == CreateVaultMode::Overwrite {
        use tauri::Manager;
        use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
        let display_name = jasper_core::security::single_line_display(&name);
        let display_parent = jasper_core::security::single_line_display(&parent);
        let mut dialog = app
            .dialog()
            .message(format!(
                "Overwrite the existing folder \"{display_name}\" in \"{display_parent}\"?"
            ))
            .title("Overwrite existing folder?")
            .kind(MessageDialogKind::Warning)
            .buttons(MessageDialogButtons::OkCancel);
        if let Some(window) = app.get_webview_window(&state.label) {
            dialog = dialog.parent(&window);
        }
        if !dialog.blocking_show() {
            return Err(VaultError::InvalidPath(
                "overwrite cancelled by user".into(),
            ));
        }
    }
    // The whole body is one lifecycle operation: the prelude reads and
    // flushes this window's current vault, which must not be torn down by
    // another command underneath it.
    lifecycle(&app, move |app, app_state| {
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
        if mode == CreateVaultMode::Overwrite {
            let target = resolve_vault_target_child(&parent, &name)?;
            if app_state
                .all_sessions()
                .iter()
                .any(|s| s.vault_root().as_ref() == Some(&target))
            {
                return Err(VaultError::InvalidPath(
                    "cannot overwrite an open vault".into(),
                ));
            }
            // Persist before replacing any files. A failed open or a crash must
            // not leave the new folder with the previous vault's approval.
            check_vault_nesting(&target, existing.iter().map(String::as_str), true)
                .map_err(VaultError::InvalidPath)?;
            let previous =
                config::resolve_vault(&state.config.lock().unwrap(), &target.to_string_lossy());
            if let Some((id, _)) = previous {
                state.config.lock().unwrap().reset_vault_approvals(&id);
                config::persist(app, &state.config).map_err(|e| VaultError::Io(e.to_string()))?;
            }
        }
        let child = prepare_new_vault_dir_with_mode(
            &parent,
            &name,
            existing.iter().map(String::as_str),
            mode,
        )?;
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

        // Same open order as open_vault: teardown any current vault, open the
        // new root, flag+persist, publish identity LAST once data is warm (#12).
        let tree = switch_to(
            app_state,
            &state,
            None,
            || teardown_current_vault(&state, app),
            || {
                let (canonical, tree, case_insensitive) = open_vault_root(&canon_str, &state, app)?;
                let id = {
                    let mut cfg = state.config.lock().unwrap();
                    let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
                    if let Some(entry) = cfg.vaults.get_mut(&id) {
                        entry.open = true;
                        entry.ts = now_ms();
                    }
                    id
                };
                if let Err(e) = crate::config::persist(app, &state.config) {
                    eprintln!("[create_vault] persist failed: {e:?}");
                }
                Ok((fresh_identity(canonical, id, case_insensitive), tree))
            },
        )?;
        // With the identity published, sync can start for this vault.
        crate::commands::sync::start(&state, app);
        Ok::<_, VaultError>(tree)
    })
    .await
}

/// Remove a vault from the registry by id.
///
/// A lifecycle operation: `remove_vault_id` refuses a vault flagged `open`,
/// and an open only sets that flag at its end. Off the gate, a removal could
/// land inside that open and leave a window showing a vault the registry no
/// longer has.
#[tauri::command]
pub async fn remove_vault(
    id: String,
    state: Session,
    app: AppHandle,
) -> Result<bool, SettingsError> {
    lifecycle(&app, move |app, _| {
        let removed = config::remove_vault_id(&mut state.config.lock().unwrap(), &id);
        if removed {
            crate::config::persist(app, &state.config)?;
            let _ = delete_window_state(app, &id);
            crate::commands::startup::delete_snapshot(app, &id);
            crate::commands::sync::forget(app, &id);
        }
        Ok(removed)
    })
    .await
}

/// List all registered vaults.
#[tauri::command]
pub fn list_vaults(state: Session) -> Vec<VaultRegistryView> {
    let active_id = state.active_vault_id();
    registry_view(&state.config.lock().unwrap().vaults, active_id.as_deref())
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
pub async fn open_vault(
    id_or_path: String,
    state: OwnerSession,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    lifecycle(&app, move |app, app_state| {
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
                return fsio::read_tree(&root);
            }
        }

        let tree = switch_to(
            app_state,
            &state,
            // One vault, one window. Checked under the gate, so it is atomic
            // with the publish below: two windows asking for the same vault
            // at once cannot both get it.
            Some(Claim::Id(&id)),
            // #27: If a different vault is already open, tear it down first so
            // its unsaved state is flushed and its registry `open` flag is
            // cleared.
            || teardown_current_vault(&state, app),
            || {
                let (canonical, tree, case_insensitive) = open_vault_root(&canon_str, &state, app)?;
                {
                    let mut cfg = state.config.lock().unwrap();
                    if let Some(entry) = cfg.vaults.get_mut(&id) {
                        entry.open = true;
                        entry.ts = now_ms();
                    }
                }
                if let Err(e) = crate::config::persist(app, &state.config) {
                    eprintln!("[open_vault] persist failed: {e:?}");
                }
                // Published last, once data is warm and the registry is
                // persisted (#12). (The metadata index is still building in
                // the background at this point; it is not security-relevant
                // and readers serve partial results.)
                Ok((
                    fresh_identity(canonical, id.clone(), case_insensitive),
                    tree,
                ))
            },
        )
        .map_err(|e| {
            // Focus the window that has it, so the caller keeps its own vault.
            if let SwitchError::HeldBy(label) = &e {
                crate::commands::window::focus_window(app, label);
            }
            VaultError::from(e)
        })?;
        // Per-device pre-paint cache for the next cold start (best-effort).
        crate::commands::startup::write_on_open(app, &state, &id, &tree);
        // With the identity published, sync can start for this vault.
        crate::commands::sync::start(&state, app);
        Ok(tree)
    })
    .await
}

/// Close the currently-open vault.
///
/// Flushes config, hotkeys, and workspace before tearing down state. If any
/// flush fails, the error is surfaced to the frontend and the vault stays open
/// (state is NOT cleared) — the user can resolve the issue (e.g. free disk
/// space) and retry instead of silently losing their workspace layout.
#[tauri::command]
pub async fn close_vault(state: OwnerSession, app: AppHandle) -> Result<(), SettingsError> {
    lifecycle(&app, move |app, _| {
        if state.active_vault_id().is_none() {
            return Ok(()); // no vault open — nothing to do
        }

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
        teardown_current_vault(&state, app);
        Ok(())
    })
    .await
}
