//! Tauri glue for "open file from outside the vault" + OS file associations.
//! The routing logic is pure and lives in [`crate::external_open`].

use crate::session::Session;
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, Manager, State};

use crate::external_open::{
    arg_to_path, openable_files_from_args, route_files, validate_openable_file, Guards, OpenEvent,
    RouteOutcome,
};
use crate::{new_vault_id, AppState, VaultError};

/// Window that receives OS-originated opens with no better target: the
/// focused vault window (a focused floating window counts as its owner),
/// else "main", else any open vault window.
pub(crate) fn primary_window_label<R: tauri::Runtime>(app: &AppHandle<R>) -> String {
    let windows = app.webview_windows();
    let state = app.try_state::<AppState>();
    let owner = |l: &str| match &state {
        Some(s) => s.owner_label(l),
        None => l.to_owned(),
    };
    if let Some((label, _)) = windows
        .iter()
        .find(|(_, w)| w.is_focused().unwrap_or(false))
    {
        let o = owner(label);
        if windows.contains_key(&o) {
            return o;
        }
    }
    if windows.contains_key("main") {
        return "main".into();
    }
    windows
        .keys()
        .filter(|l| !l.starts_with("floating-") && !l.starts_with("plugin-trust-"))
        .min()
        .cloned()
        .unwrap_or_else(|| "main".into())
}

/// The vault an event asks for, if it names one: `cli://open-vault` carries
/// the id itself, `cli://deep-link` a `vault_id` (null = the active vault).
pub(crate) fn vault_named_by(name: &str, payload: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let id = match name {
        "cli://open-vault" => &value,
        super::deep_link::DEEP_LINK_EVENT => value.get("vault_id")?,
        _ => return None,
    };
    id.as_str().map(str::to_owned)
}

/// Where an event should go: when it names a vault already open in some
/// window, that window (so a file in vault B never lands in vault A's window);
/// otherwise the primary window.
pub(crate) fn target_for_event<R: tauri::Runtime>(
    app: &AppHandle<R>,
    name: &str,
    payload: &str,
) -> String {
    if let (Some(state), Some(id)) = (app.try_state::<AppState>(), vault_named_by(name, payload)) {
        if let Some(s) = state.session_for_vault(&id) {
            if app.get_webview_window(&s.label).is_some() {
                return s.label.clone();
            }
        }
    }
    primary_window_label(app)
}

/// The live window that shows vault `id`, or was just made to open it (a cold
/// start reopens several). Such a window may not listen yet: only for events
/// that go through the queue.
pub(crate) fn window_for_vault(app: &AppHandle, state: &AppState, id: &str) -> Option<String> {
    let label = match state.session_for_vault(id) {
        Some(s) => s.label.clone(),
        None => super::window::pending_boot_window(id)?,
    };
    app.get_webview_window(&label).is_some().then_some(label)
}

/// Target for a batch: the first event naming a vault decides, else primary.
pub(crate) fn delivery_target(app: &AppHandle, state: &AppState, events: &[OpenEvent]) -> String {
    events
        .iter()
        .find_map(|(n, p)| vault_named_by(n, p))
        .and_then(|id| window_for_vault(app, state, &id))
        .unwrap_or_else(|| primary_window_label(app))
}

/// Vault id open in the primary window, for CLI dispatch ("the active vault").
pub(crate) fn primary_vault_id<R: tauri::Runtime>(app: &AppHandle<R>) -> Option<String> {
    let state = app.try_state::<AppState>()?;
    let s = state.existing_session(&primary_window_label(app))?;
    s.active_vault_id()
}

/// Route validated canonical files under the registry lock and persist the
/// registry if a temporary vault was added. `active` is the vault open in the
/// window the events will go to. The config guard is dropped before returning
/// (never held across emits / IPC).
fn route_locked(
    state: &AppState,
    app: &AppHandle,
    active: Option<String>,
    files: &[PathBuf],
) -> RouteOutcome {
    let out = {
        let mut cfg = state.config.lock().unwrap();
        route_files(
            &mut cfg,
            files,
            active.as_deref(),
            &Guards::current(),
            new_vault_id,
        )
    };
    if out.registry_changed {
        if let Err(e) = crate::config::persist(app, &state.config) {
            eprintln!("[external-open] registry persist failed: {e:?}");
        }
    }
    out
}

/// Vault id open in window `label`, if any.
fn active_in(state: &AppState, label: &str) -> Option<String> {
    state
        .existing_session(label)
        .and_then(|s| s.active_vault_id())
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
    session: Session,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<(String, String)>, VaultError> {
    let file = arg_to_path(&path, None)
        .and_then(|p| validate_openable_file(&p))
        .ok_or_else(|| {
            VaultError::InvalidPath("not an existing .md, .markdown, .base or .canvas file".into())
        })?;
    let out = route_locked(&state, &app, session.active_vault_id(), &[file]);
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
    let active = active_in(&state, &primary_window_label(app));
    let out = route_locked(&state, app, active, &files);
    deliver_to_primary(app, &state, out.events, &out.errors);
}

/// Show + focus the target window (the one that has the vault the events name,
/// else the primary one), then emit `events` now if its frontend is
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
    let target = delivery_target(app, state, &events);
    if let Some(win) = app.get_webview_window(&target) {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
    let ready = state
        .external_open
        .lock()
        .unwrap()
        .deliver_or_queue(&target, events);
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

/// Drain the OS opens queued for `label`, which is marked ready for live
/// delivery from then on. The primary window also gets those of closed windows.
pub(crate) fn drain_external_for(
    app: &AppHandle,
    state: &AppState,
    label: &str,
) -> Vec<(String, String)> {
    let primary = primary_window_label(app);
    let windows = app.webview_windows();
    stringify(
        state
            .external_open
            .lock()
            .unwrap()
            .drain_for(label, &primary, |l| windows.contains_key(l)),
    )
}
