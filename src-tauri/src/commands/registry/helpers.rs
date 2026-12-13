use crate::session::VaultSession;
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Manager};

use super::super::helpers::{
    flush_hotkeys, flush_types_config, flush_vault_config, flush_workspace,
};
use super::types::{CreateVaultMode, VaultTargetInfo};
use crate::VaultError;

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

/// Validate a single-component vault folder name (no separators, traversal, or
/// Windows reserved/ADS hazards) and return the trimmed slice.
pub(crate) fn validate_vault_name(name: &str) -> Result<&str, VaultError> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(VaultError::InvalidPath("vault name is empty".into()));
    }
    if trimmed.contains('/') || trimmed.contains('\\') || trimmed == "." || trimmed == ".." {
        return Err(VaultError::InvalidPath("invalid vault name".into()));
    }
    crate::security::validate_component_name(std::ffi::OsStr::new(trimmed))?;
    Ok(trimmed)
}

/// Reject `candidate` when it sits inside (or encloses) an existing vault.
/// When `allow_same` is true, an exact match (`candidate == existing`) is
/// permitted so idempotent re-adds or `UseExisting`/`Overwrite` flows succeed.
pub(crate) fn check_vault_nesting<'a>(
    candidate: &Path,
    existing: impl IntoIterator<Item = &'a str>,
    allow_same: bool,
) -> Result<(), String> {
    for raw in existing {
        let existing_path = PathBuf::from(raw);
        if allow_same && candidate == existing_path {
            continue;
        }
        if candidate.starts_with(&existing_path) || existing_path.starts_with(candidate) {
            return Err(format!(
                "cannot register a vault nested with another vault: {existing_path:?}"
            ));
        }
    }
    Ok(())
}

/// Validate `name`, canonicalize `parent`, ensure `parent` is a directory, and
/// reject targets inside the app's install directory.
pub(crate) fn resolve_vault_target_child(parent: &str, name: &str) -> Result<PathBuf, VaultError> {
    let trimmed = validate_vault_name(name)?;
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
    Ok(child)
}

/// Inspect `<parent>/<name>` without following symlinks or modifying disk.
pub(crate) fn inspect_vault_target_dir<'a>(
    parent: &str,
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<VaultTargetInfo, VaultError> {
    let child = resolve_vault_target_child(parent, name)?;
    let existing_vec: Vec<&str> = existing.into_iter().collect();
    let already_registered = existing_vec.iter().any(|p| Path::new(p) == child);
    let nested_conflict = check_vault_nesting(&child, existing_vec.iter().copied(), true).is_err();
    let target_path = child.to_string_lossy().into_owned();

    let meta = match std::fs::symlink_metadata(&child) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(VaultTargetInfo {
                exists: false,
                is_dir: false,
                is_symlink: false,
                is_empty: false,
                entry_count: 0,
                has_jasper: false,
                has_obsidian: false,
                already_registered,
                nested_conflict,
                target_path,
            });
        }
        Err(e) => return Err(VaultError::Io(e.to_string())),
    };

    let is_symlink = meta.file_type().is_symlink();
    let is_dir = !is_symlink && meta.is_dir();
    let mut entry_count = 0usize;
    let mut has_jasper = false;
    let mut has_obsidian = false;
    if is_dir {
        const MAX_SCAN: usize = 1000;
        let rd = std::fs::read_dir(&child).map_err(|e| VaultError::Io(e.to_string()))?;
        for entry in rd {
            let _ = entry.map_err(|e| VaultError::Io(e.to_string()))?;
            entry_count += 1;
            if entry_count >= MAX_SCAN {
                break;
            }
        }
        has_jasper = child.join(".jasper").is_dir();
        has_obsidian = child.join(".obsidian").is_dir();
    }

    Ok(VaultTargetInfo {
        exists: true,
        is_dir,
        is_symlink,
        is_empty: is_dir && entry_count == 0,
        entry_count,
        has_jasper,
        has_obsidian,
        already_registered,
        nested_conflict,
        target_path,
    })
}

/// Validate + create a new vault directory `name` under `parent`, seeded with a
/// Welcome note. This is the pure filesystem/validation core of [`create_vault`]
/// (no `AppHandle`/`State`), factored out so the security-relevant paths (name
/// validation, nesting, atomic-exclusive create) are unit-testable. `existing`
/// is the set of already-registered vault paths, used to reject a nested vault.
/// Returns the created directory path.
#[cfg(test)]
pub(crate) fn prepare_new_vault_dir<'a>(
    parent: &str,
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
) -> Result<PathBuf, VaultError> {
    prepare_new_vault_dir_with_mode(parent, name, existing, CreateVaultMode::Strict)
}

/// Mode-aware variant of [`prepare_new_vault_dir`]. In `Overwrite` mode,
/// existing directories are moved to the OS Trash (never permanently unlinked).
pub(crate) fn prepare_new_vault_dir_with_mode<'a>(
    parent: &str,
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
    mode: CreateVaultMode,
) -> Result<PathBuf, VaultError> {
    prepare_new_vault_dir_with_remover(parent, name, existing, mode, |p| {
        trash::delete(p)
            .map_err(|e| VaultError::Io(format!("could not move existing folder to trash: {e}")))
    })
}

/// Testable core of [`prepare_new_vault_dir_with_mode`] taking an injectable
/// `remove_existing` closure so tests never touch the OS Trash.
pub(crate) fn prepare_new_vault_dir_with_remover<'a>(
    parent: &str,
    name: &str,
    existing: impl IntoIterator<Item = &'a str>,
    mode: CreateVaultMode,
    remove_existing: impl FnOnce(&Path) -> Result<(), VaultError>,
) -> Result<PathBuf, VaultError> {
    let child = resolve_vault_target_child(parent, name)?;
    let allow_same = mode != CreateVaultMode::Strict;
    check_vault_nesting(&child, existing, allow_same).map_err(VaultError::InvalidPath)?;

    match mode {
        CreateVaultMode::Strict => {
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
        }
        CreateVaultMode::UseExisting => match std::fs::symlink_metadata(&child) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                std::fs::create_dir(&child).map_err(|e| VaultError::Io(e.to_string()))?;
                std::fs::write(child.join("Welcome.md"), WELCOME_NOTE)
                    .map_err(|e| VaultError::Io(e.to_string()))?;
            }
            Err(e) => return Err(VaultError::Io(e.to_string())),
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(VaultError::InvalidPath(
                        "target path is not a directory".into(),
                    ));
                }
                let is_empty = std::fs::read_dir(&child)
                    .map_err(|e| VaultError::Io(e.to_string()))?
                    .next()
                    .is_none();
                if is_empty {
                    std::fs::write(child.join("Welcome.md"), WELCOME_NOTE)
                        .map_err(|e| VaultError::Io(e.to_string()))?;
                }
            }
        },
        CreateVaultMode::Overwrite => {
            match std::fs::symlink_metadata(&child) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(VaultError::Io(e.to_string())),
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(VaultError::InvalidPath(
                            "refusing to overwrite a symbolic link".into(),
                        ));
                    }
                    if !meta.is_dir() {
                        return Err(VaultError::InvalidPath(
                            "refusing to overwrite a file".into(),
                        ));
                    }
                    remove_existing(&child)?;
                }
            }
            std::fs::create_dir(&child).map_err(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    VaultError::AlreadyExists
                } else {
                    VaultError::Io(e.to_string())
                }
            })?;
            std::fs::write(child.join("Welcome.md"), WELCOME_NOTE)
                .map_err(|e| VaultError::Io(e.to_string()))?;
        }
    }
    Ok(child)
}

/// Run a vault lifecycle body (open, close, switch, create, registry removal)
/// on the blocking pool, as the one lifecycle operation in flight
/// (`lifecycle_gate`). Sessions of windows destroyed since the last one are
/// torn down first.
///
/// These bodies used to be sync commands on the main thread and were the
/// app's longest freezes (flushes behind the 60 s mutation watchdog, the tree
/// read, the worker join). Nothing in `body` may wait for the main thread: no
/// window getter (`is_resizable`, `current_monitor`, ...), no dialog.
pub(crate) async fn lifecycle<T, F>(app: &AppHandle, body: F) -> T
where
    T: Send + 'static,
    F: FnOnce(&AppHandle, &crate::AppState) -> T + Send + 'static,
{
    let app = app.clone();
    super::super::helpers::blocking(move || {
        let app_state = app.state::<crate::AppState>();
        app_state.lifecycle.run(
            |session, keep_open| retire_session(session, &app, keep_open),
            || body(&app, &app_state),
        )
    })
    .await
}

/// Tear down every session queued by a destroyed window, on this thread.
pub(crate) fn drain_retiring(app: &AppHandle) {
    let Some(app_state) = app.try_state::<crate::AppState>() else {
        return;
    };
    app_state.lifecycle.run(
        |session, keep_open| retire_session(session, app, keep_open),
        || (),
    );
}

/// Teardown the currently-open vault: flush config/hotkeys/workspace, clear the
/// registry `open` flag, persist, and reset all in-memory vault state. Used by
/// [`close_vault`] and by vault-switch paths ([`open_vault`], [`set_vault`]) so
/// switching vaults doesn't silently abandon the previous vault's unsaved state
/// or leave its registry entry stuck at `open: true`.
pub(crate) fn teardown_current_vault(state: &VaultSession, app: &AppHandle) {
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
    drop(cfg);
    if let Err(e) = crate::config::persist(app, &state.config) {
        eprintln!("[teardown] persist failed: {e:?}");
    }
    // Only this window's web viewers (and its floating pop-outs'): closing
    // one window's vault must not close another window's viewers.
    let group = app
        .try_state::<crate::AppState>()
        .map(|s| s.window_group(&state.label))
        .unwrap_or_else(|| vec![state.label.clone()]);
    for label in &group {
        crate::commands::webviewer::close_all_for_window(app, label);
    }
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
    let _ = crate::session::emit_to_session(
        app,
        &state.label,
        crate::indexer::EVENT_READY,
        state.index.progress(),
    );
    *state.active_vault_config.lock().unwrap() = serde_json::Map::new();
    state.pending_vault_config.lock().unwrap().clear();
    *state.active_types_config.lock().unwrap() = serde_json::Map::new();
    *state.watcher.lock().unwrap() = None;
    *state.mutator.lock().unwrap() = None;
}

/// A vault window was destroyed: release its session. Runs under the lifecycle
/// gate, through [`lifecycle`] / [`drain_retiring`] only. When other vault
/// windows remain (the user closed just this one), the vault is torn down and
/// its registry `open` flag cleared, like Obsidian closing one vault window.
/// When the app is quitting (or this was the last window), state is flushed
/// but `open` stays set so the next launch reopens the vault.
pub(crate) fn retire_session(session: &VaultSession, app: &AppHandle, keep_open: bool) {
    if !keep_open {
        teardown_current_vault(session, app);
        return;
    }
    if session.active_vault_id().is_none() || session.active_vault_is_temporary() {
        // Nothing to keep, or a temporary vault that must not survive a
        // restart (startup also prunes these).
        teardown_current_vault(session, app);
        return;
    }
    for (what, r) in [
        ("config", flush_vault_config(session)),
        ("hotkeys", flush_hotkeys(session)),
        ("workspace", flush_workspace(session)),
        ("types config", flush_types_config(session)),
    ] {
        if let Err(e) = r {
            eprintln!("[retire] {what} flush failed: {e:?}");
        }
    }
    session.clear_identity();
    session.index.cancel();
    *session.watcher.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *session.mutator.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
