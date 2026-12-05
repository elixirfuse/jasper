//! Tauri glue for "open file from outside the vault" + OS file associations.
//! The routing logic is pure and lives in [`crate::external_open`].

use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::external_open::{
    arg_to_path, openable_files_from_args, route_files, validate_openable_file, Guards, OpenEvent,
    RouteOutcome,
};
use crate::{new_vault_id, save_global, AppState, VaultError};

/// Window that receives OS-originated opens: the Starter Window when it exists
/// (it is the only visible window then, and is used as the full app once a
/// vault is picked in it), otherwise "main".
pub(crate) fn primary_window_label(app: &AppHandle) -> &'static str {
    if app.get_webview_window("starter").is_some() {
        "starter"
    } else {
        "main"
    }
}

/// Route validated canonical files under the registry lock and persist the
/// registry if a temporary vault was added. The config guard is dropped before
/// returning (never held across emits / IPC).
fn route_locked(state: &AppState, app: &AppHandle, files: &[PathBuf]) -> RouteOutcome {
    let active = state.active_vault_id();
    let mut cfg = state.config.lock().unwrap();
    let out = route_files(
        &mut cfg,
        files,
        active.as_deref(),
        &Guards::current(),
        new_vault_id,
    );
    if out.registry_changed {
        if let Err(e) = save_global(app, &cfg) {
            eprintln!("[external-open] registry persist failed: {e:?}");
        }
    }
    out
}

fn stringify(events: Vec<OpenEvent>) -> Vec<(String, String)> {
    events
        .into_iter()
        .map(|(n, p)| (n.to_string(), p))
        .collect()
}

/// "Open file from outside the vault…" (file picker). Validates `path`
/// (existing regular file, .md/.markdown/.base/.canvas), registers its parent
/// as a temporary vault when it isn't inside a registered one, and returns the
/// `cli://open-vault` / `cli://open-file` events for the caller's window to
/// dispatch. Opens nothing itself: the frontend's normal open_vault path does.
#[tauri::command]
pub fn open_external_file(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<(String, String)>, VaultError> {
    let file = arg_to_path(&path, None)
        .and_then(|p| validate_openable_file(&p))
        .ok_or_else(|| {
            VaultError::InvalidPath("not an existing .md, .markdown, .base or .canvas file".into())
        })?;
    let out = route_locked(&state, &app, &[file]);
    if let Some(err) = out.errors.into_iter().next() {
        return Err(VaultError::InvalidPath(err));
    }
    Ok(stringify(out.events))
}

/// Route OS-originated files (macOS `RunEvent::Opened`, Windows/Linux argv,
/// second-instance argv) to the primary window: show + focus it, then emit
/// now if its frontend is up, else queue for its boot-time drain.
pub(crate) fn handle_os_open(app: &AppHandle, files: Vec<PathBuf>) {
    if files.is_empty() {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let out = route_locked(&state, app, &files);
    deliver_to_primary(app, &state, out.events, &out.errors);
}

/// Show + focus the primary window, then emit `events` now if its frontend is
/// up, else queue them for its boot-time drain. `errors` are logged and sent
/// as `app://open-external-failed` (toasted by the target window). Shared by
/// OS file opens and `jasper://` deep links (commands/deep_link.rs).
pub(crate) fn deliver_to_primary(
    app: &AppHandle,
    state: &AppState,
    events: Vec<OpenEvent>,
    errors: &[String],
) {
    for e in errors {
        eprintln!("[external-open] {e}");
    }
    let target = primary_window_label(app);
    if let Some(win) = app.get_webview_window(target) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let ready = state
        .external_open
        .lock()
        .unwrap()
        .deliver_or_queue(target, events);
    // Payload carries the target label: JS `event.listen` is target-Any, so
    // every window hears the emit; only the target window acts on it.
    if let Some(events) = ready {
        let payload = serde_json::json!({ "target": target, "events": stringify(events) });
        if let Err(e) = app.emit("app://open-external", payload) {
            eprintln!("[external-open] emit failed: {e:?}");
        }
    }
    if !errors.is_empty() {
        let payload = serde_json::json!({ "target": target, "errors": errors });
        let _ = app.emit("app://open-external-failed", payload);
    }
}

/// Validate argv tokens (Windows/Linux file associations; argv[0] skipped)
/// and route any openable files. Returns true if at least one was found, so
/// the caller skips CLI-style argv dispatch for this launch.
pub(crate) fn handle_os_open_args(app: &AppHandle, argv: &[String], cwd: Option<&Path>) -> bool {
    let files = openable_files_from_args(argv, cwd);
    if files.is_empty() {
        return false;
    }
    handle_os_open(app, files);
    true
}

/// macOS `RunEvent::Opened` URLs (Finder double-click / "Open With").
#[cfg(target_os = "macos")]
pub(crate) fn handle_opened_urls(app: &AppHandle, urls: &[tauri::Url]) {
    let files: Vec<PathBuf> = urls
        .iter()
        .filter_map(|u| u.to_file_path().ok())
        .filter_map(|p| validate_openable_file(&p))
        .collect();
    handle_os_open(app, files);
}

/// Drain queued OS opens for `label` (only the current primary window gets
/// them, and is marked ready for live delivery from then on).
pub(crate) fn drain_external_for(
    app: &AppHandle,
    state: &AppState,
    label: &str,
) -> Vec<(String, String)> {
    let target = primary_window_label(app);
    stringify(state.external_open.lock().unwrap().drain_for(label, target))
}
