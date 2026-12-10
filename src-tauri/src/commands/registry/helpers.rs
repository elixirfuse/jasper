use std::path::{Path, PathBuf};
use tauri::{AppHandle, State};

use super::super::helpers::{
    flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace,
};
use crate::{save_global, AppState, VaultError};

/// Seed content for a freshly-created vault so it isn't empty on first open —
/// mirrors the built-in Welcome shown on first run.
pub(crate) const WELCOME_NOTE: &str = "# Welcome\n\nWelcome to your Jasper vault. Start typing here...\n\nThis is the Jasper note-taking app UI.\n\n- Use the left sidebar to navigate files\n- Click the ribbon icons to trigger actions\n- Open Settings with `Cmd+,`\n";

/// Canonicalize `candidate` (or its parent + leaf when `candidate` does not yet
/// exist) and check whether it sits inside (or equals) `base` (Obsidian 1.15.1
/// parity: prevents registering or creating a vault inside the app's install
/// directory where auto-updaters overwrite files).
pub(crate) fn is_inside_dir(candidate: &Path, base: &Path) -> bool {
    let Ok(base_canon) = base.canonicalize() else {
        return false;
    };
    let cand_canon = match candidate.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            let Some(parent) = candidate.parent().and_then(|p| p.canonicalize().ok()) else {
                return false;
            };
            match candidate.file_name() {
                Some(name) => parent.join(name),
                None => parent,
            }
        }
    };
    cand_canon.starts_with(&base_canon)
}

/// Directory containing the running Jasper executable (canonicalized).
pub(crate) fn app_install_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent()?.canonicalize().ok()
}

/// Validate + create a new vault directory `name` under `parent`, seeded with a
/// Welcome note. This is the pure filesystem/validation core of [`create_vault`]
/// (no `AppHandle`/`State`), factored out so the security-relevant paths (name
/// validation, nesting, atomic-exclusive create) are unit-testable. `existing`
/// is the set of already-registered vault paths, used to reject a nested vault.
/// Returns the created directory path.
pub(crate) fn prepare_new_vault_dir<'a>(
    parent: &str,
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<PathBuf, VaultError> {
    // Validate the folder name: a single component, no separators/traversal, and
    // the same Windows filename hazards resolve_in_vault rejects (reserved DOS
    // names, ADS `:`, trailing dot/space) so a synced vault stays portable.
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(VaultError::InvalidPath("vault name is empty".into()));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed == "." || trimmed == ".." {
        return Err(VaultError::InvalidPath("invalid vault name".into()));
    }
    crate::security::validate_component_name(std::ffi::OsStr::new(trimmed))?;

    let parent_canon = PathBuf::from(parent)
        .canonicalize()
        .map_err(|e| VaultError::Io(e.to_string()))?;
    if !parent_canon.is_dir() {
        return Err(VaultError::InvalidPath("parent is not a directory".into()));
    }
    let child = parent_canon.join(trimmed);

    if let Some(install_dir) = app_install_dir() {
        if is_inside_dir(&child, &install_dir) {
            return Err(VaultError::InvalidPath(
                "cannot create a vault inside the application installation folder".into(),
            ));
        }
    }

    // #43 nesting guard: refuse a new vault inside (or containing) a registered
    // one — overlapping watcher scopes / `.jasper/` dirs would be indexed as
    // content. Mirrors add_vault's loop.
    for existing in existing {
        let existing = PathBuf::from(existing);
        if child.starts_with(&existing) || existing.starts_with(&child) {
            return Err(VaultError::InvalidPath(format!(
                "cannot create a vault nested with another vault: {existing:?}"
            )));
        }
    }

    // create_dir is atomic-exclusive: if anything already exists at `child`
    // (file, dir, or symlink) it fails with AlreadyExists — race-free, no TOCTOU
    // exists()-then-create window.
    std::fs::create_dir(&child).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            VaultError::AlreadyExists
        } else {
            VaultError::Io(e.to_string())
        }
    })?;
    std::fs::write(child.join("Welcome.md"), WELCOME_NOTE)
        .map_err(|e| VaultError::Io(e.to_string()))?;
    Ok(child)
}

/// Teardown the currently-open vault: flush config/hotkeys/workspace, clear the
/// registry `open` flag, persist, and reset all in-memory vault state. Used by
/// [`close_vault`] and by vault-switch paths ([`open_vault`], [`set_vault`]) so
/// switching vaults doesn't silently abandon the previous vault's unsaved state
/// or leave its registry entry stuck at `open: true`.
pub(crate) fn teardown_current_vault(state: &State<AppState>, app: &AppHandle) {
    let id = match state.active_vault_id() {
        Some(id) => id,
        None => return,
    };

    if let Err(e) = flush_vault_config(state) {
        eprintln!("[teardown] config flush failed: {e:?}");
    }
    if let Err(e) = flush_hotkeys(state) {
        eprintln!("[teardown] hotkeys flush failed: {e:?}");
    }
    if let Err(e) = flush_workspace(state) {
        eprintln!("[teardown] workspace flush failed: {e:?}");
    }
    if let Err(e) = flush_types_config(state) {
        eprintln!("[teardown] types config flush failed: {e:?}");
    }
    let mut cfg = state.config.lock().unwrap();
    // A temporary vault leaves no registry trace once closed/switched away from.
    let was_temporary = cfg.vaults.get(&id).is_some_and(|e| e.temporary);
    if was_temporary {
        cfg.vaults.remove(&id);
    } else if let Some(entry) = cfg.vaults.get_mut(&id) {
        entry.open = false;
    }
    if let Err(e) = save_global(app, &cfg) {
        eprintln!("[teardown] persist failed: {e:?}");
    }
    drop(cfg);
    crate::commands::webviewer::close_all_webviews(app);
    if was_temporary {
        let _ = crate::delete_window_state(app, &id);
    }

    // Clear the identity (root/id/token/case-insensitivity) in one swap: a
    // still-referenced jasper-vault:// URL from the just-closed vault now 503s
    // (no vault open) instead of resolving against whatever opens next.
    state.clear_identity();
    // Invalidate any in-flight background index build for the closed vault so
    // it stops writing into the shared cache (indexer module docs).
    state.index.cancel();
    // Tell the frontend no build is pending any more, or a close mid-build
    // would leave the status-bar "Indexing" indicator up forever.
    {
        use tauri::Emitter;
        let _ = app.emit(crate::indexer::EVENT_READY, state.index.progress());
    }
    *state.active_vault_config.lock().unwrap() = serde_json::Map::new();
    *state.active_types_config.lock().unwrap() = serde_json::Map::new();
    *state.watcher.lock().unwrap() = None;
    *state.mutator.lock().unwrap() = None;
}
