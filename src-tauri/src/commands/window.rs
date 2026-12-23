//! Multi-window foundation (EH-0001/EH-0002): spawn OS-level floating windows
//! that each host a single detached workspace leaf, "popped out" of the main
//! window's split tree.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindowBuilder};

use crate::popouts::MAX_PER_WINDOW;
use crate::{AppState, VaultError};

/// Monotonic counter backing floating-window labels. Only needs to be unique
/// within this process run — labels don't need to survive a restart, since a
/// fresh boot re-derives every window from `WorkspaceState::floating_windows`.
static WINDOW_COUNTER: AtomicU32 = AtomicU32::new(0);

/// Single-leaf subtrees handed to freshly-spawned floating windows, keyed by
/// window label. A new floating window fetches (and consumes) its entry once
/// its own boot sequence starts — see the frontend detection bite. Kept as
/// process-lifetime storage rather than `AppState`: a floating window's
/// subtree here is transient boot-handoff data, not persisted vault state
/// (the persisted copy lives in `WorkspaceState::floating_windows`).
fn floating_subtrees() -> &'static Mutex<HashMap<String, Value>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Value>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Spawn a detached OS-level window hosting a single workspace leaf.
///
/// `subtree` is the single-leaf `WorkspaceNode` (as JSON) the new window
/// should mount standalone; `x`/`y`/`width`/`height`/`maximized` mirror
/// `FloatingWindow`'s persisted bounds (`workspace.rs`). Returns the new
/// window's label so the caller can track/target it later (e.g. to persist
/// its live bounds back into `WorkspaceState::floating_windows`).
///
/// Width/height are clamped to a sane minimum so a corrupt or zeroed saved
/// bound can't spawn an invisible sliver window with no on-screen way to
/// resize it back.
// Tauri command arguments map 1:1 to the JS invoke payload plus injected
// handles; bundling them into a struct would change the IPC shape.
//
// `async`: `WebviewWindowBuilder::build()` deadlocks on Windows when called
// from a synchronous command (those run on the main thread, which the build
// needs to pump). An async command runs on the async runtime instead.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn open_floating_leaf(
    subtree: Value,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    maximized: bool,
    app: AppHandle,
    webview: tauri::Webview,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let n = WINDOW_COUNTER.fetch_add(1, Ordering::SeqCst);
    let label = format!("floating-{n}");
    // The pop-out shares the SPAWNING window's vault session (set from the
    // Rust-side caller label, before the window can issue any command).
    state.alias_window(&label, webview.label());
    let refused = if state.session(&label).vault_root().is_none() {
        Some("no vault is open")
    } else if state.popouts.of_owner(&state.owner_label(&label)).len() > MAX_PER_WINDOW {
        Some("too many pop-out windows")
    } else {
        None
    };
    if let Some(reason) = refused {
        state.forget_window(&label);
        return Err(reason.into());
    }

    // Stash the subtree before the window is built so it's already available
    // the instant the new window's own boot sequence asks for it.
    floating_subtrees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(label.clone(), subtree);

    let width = width.max(320.0);
    let height = height.max(240.0);

    let window = match WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title("Jasper")
        .position(x, y)
        .inner_size(width, height)
        .build()
    {
        Ok(w) => w,
        Err(e) => {
            // Build failed: drop the stashed subtree so it can't leak — nothing
            // will ever consume it now that the window won't boot.
            floating_subtrees()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&label);
            state.forget_window(&label);
            return Err(e.to_string());
        }
    };

    // A saved position from a since-disconnected monitor would place the window
    // off every current screen with no on-screen way to drag it back. If the
    // requested top-left isn't on any monitor, center it on the primary screen.
    if !position_on_monitor(&window, x, y) {
        let _ = window.center();
    }

    if maximized {
        let _ = window.maximize();
    }

    Ok(label)
}

/// True if logical `(x, y)` falls inside any currently-connected monitor.
/// Bounds are compared in logical coordinates to match the logical position
/// passed to [`WebviewWindowBuilder::position`]. If the monitor list can't be
/// read, trusts the caller's bounds (returns true) rather than second-guessing.
fn position_on_monitor(window: &tauri::WebviewWindow, x: f64, y: f64) -> bool {
    let monitors = match window.available_monitors() {
        Ok(m) if !m.is_empty() => m,
        _ => return true, // can't enumerate → don't override the caller
    };
    monitors.iter().any(|m| {
        let scale = m.scale_factor();
        let pos = m.position().to_logical::<f64>(scale);
        let size = m.size().to_logical::<f64>(scale);
        x >= pos.x && x < pos.x + size.width && y >= pos.y && y < pos.y + size.height
    })
}

/// Consume the single-leaf subtree stashed for `label` by [`open_floating_leaf`].
///
/// Called by the floating window's own boot sequence once it detects (via
/// its window label) that it's a floating leaf, not the main window. Removes
/// the entry on read: a floating window only ever asks for its subtree once
/// per boot, and leaving stale entries around would leak memory across a
/// long-running session that opens/closes many floating windows.
#[tauri::command]
pub fn take_floating_subtree(label: String) -> Option<Value> {
    floating_subtrees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&label)
}

/// Backstop cleanup for a window that closed without ever consuming its stashed
/// subtree (JS boot error, immediate user close, webview crash). Called from
/// the global `WindowEvent::Destroyed` handler in `lib.rs`. Without it the
/// stashed value would live for the whole process run — see `floating_subtrees`.
pub fn forget_floating_subtree(label: &str) {
    floating_subtrees()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(label);
}

// ── Vault windows (one vault per top-level window) ───────

/// Window label -> vault id the window should open when its frontend boots.
/// Read by the window itself via [`take_window_boot_vault`], keyed by the
/// Rust-side caller label, so one window cannot take another's handoff.
fn boot_vaults() -> &'static Mutex<HashMap<String, String>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Record that window `label` should open vault `id` on boot.
pub(crate) fn set_boot_vault(label: &str, id: &str) {
    boot_vaults()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(label.to_owned(), id.to_owned());
}

/// A window spawned for vault `id` that has not taken its handoff yet.
pub(crate) fn pending_boot_window(id: &str) -> Option<String> {
    boot_vaults()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(_, v)| v.as_str() == id)
        .map(|(label, _)| label.clone())
}

pub fn forget_boot_vault(label: &str) {
    boot_vaults()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(label);
}

/// The vault this window was spawned for (cold-start reopen or "open in new
/// window"), taken once. `None` for a window with no handoff.
#[tauri::command]
pub fn take_window_boot_vault(webview: tauri::Webview) -> Option<String> {
    boot_vaults()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(webview.label())
}

/// Spawn a new top-level window that opens registered vault `id` on boot.
/// Returns the new window's label. No vault state is touched here: the new
/// window opens the vault itself through `open_vault`, into its own session.
pub(crate) fn spawn_vault_window(app: &AppHandle, id: &str) -> Result<String, VaultError> {
    let n = WINDOW_COUNTER.fetch_add(1, Ordering::SeqCst);
    let label = format!("vault-{n}");
    set_boot_vault(&label, id);
    match WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("Jasper")
        .inner_size(1440.0, 900.0)
        .center()
        .build()
    {
        Ok(win) => {
            super::startup::enlarge_window_to_screen(&win);
            Ok(label)
        }
        Err(e) => {
            forget_boot_vault(&label);
            Err(VaultError::Io(e.to_string()))
        }
    }
}

/// Focus the window that has vault `id` open. Returns its label, or `None`
/// when no live window has it.
pub(crate) fn focus_vault_window(app: &AppHandle, state: &AppState, id: &str) -> Option<String> {
    let session = state.session_for_vault(id)?;
    focus_window(app, &session.label).then(|| session.label.clone())
}

/// Bring window `label` to the front; false when it does not exist. Sends
/// only (no window getter), so it is safe under the lifecycle gate.
pub(crate) fn focus_window(app: &AppHandle, label: &str) -> bool {
    let Some(win) = app.get_webview_window(label) else {
        return false;
    };
    let _ = win.unminimize();
    let _ = win.show();
    let _ = win.set_focus();
    true
}

/// "Open in new window" from the vault switcher: focus the window that
/// already has vault `id` open (a vault is never open in two windows: two
/// watchers and mutation workers on one folder would race), else spawn one.
/// Returns the label of the window showing the vault.
///
/// `async` for the same Windows build deadlock as [`open_floating_leaf`]. It
/// publishes no vault identity (the new window does that itself through
/// `open_vault`, under the lifecycle gate), so it needs no gate of its own.
#[tauri::command]
pub async fn open_vault_window(
    id: String,
    state: State<'_, AppState>,
    app: AppHandle,
) -> Result<String, VaultError> {
    let known = state
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .vaults
        .contains_key(&id);
    if !known {
        return Err(VaultError::NotFound);
    }
    // Check-then-spawn is one step: the vault is in no session until the new
    // window boots and opens it, so two quick calls would otherwise both
    // spawn, and the loser would sit vault-less (`open_vault` refuses it).
    static SPAWNING: Mutex<()> = Mutex::new(());
    let _spawning = SPAWNING.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(label) = focus_vault_window(&app, &state, &id) {
        return Ok(label);
    }
    if let Some(label) = pending_boot_window(&id) {
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.set_focus();
            return Ok(label);
        }
    }
    spawn_vault_window(&app, &id)
}
