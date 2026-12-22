//! Closing pop-outs before their vault goes away, and keeping the owner's
//! layout in step with them. The rules are in `popouts.rs`.

use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager, State, Webview};

use crate::popouts::{is_popout, Bounds, CloseReply, CloseStep, PopoutState};
use crate::{AppState, VaultError};

#[derive(Clone, Serialize)]
pub struct ClosedPopout {
    label: String,
    state: Option<PopoutState>,
}

#[derive(Serialize)]
pub struct ClosePopoutsResult {
    /// `closed`: all gone. `kept`: the user kept unsaved text in one.
    /// `stuck`: one does not answer.
    outcome: &'static str,
    /// The ones that did close, with what they last showed.
    closed: Vec<ClosedPopout>,
}

/// Close the calling window's pop-outs and wait until each has saved its text
/// and is gone. The window calls this BEFORE it closes or switches vault: the
/// pop-outs save through its session.
///
/// One at a time, so that at most one asks about unsaved text and the rest
/// stay open when the user keeps it. `force` ends them without asking, for a
/// page that no longer answers; the frontend confirms that first.
#[tauri::command]
pub async fn close_popouts(
    force: bool,
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<ClosePopoutsResult, VaultError> {
    if is_popout(webview.label()) {
        return Err(VaultError::InvalidPath(
            "a pop-out has no pop-outs of its own".into(),
        ));
    }
    let popouts = &state.popouts;
    let mut closed = Vec::new();
    for label in popouts.of_owner(webview.label()) {
        let Some(win) = app.get_webview_window(&label) else {
            popouts.remove(&label);
            continue;
        };
        popouts.ask_to_close(&label, Instant::now());
        let sent = if force { win.destroy() } else { win.close() };
        if let Err(e) = sent {
            eprintln!("[popout] closing {label} failed: {e:?}");
        }
        let outcome = loop {
            match popouts.close_step(&label, Instant::now()) {
                CloseStep::Wait => tokio::time::sleep(Duration::from_millis(20)).await,
                CloseStep::Gone(state) => {
                    closed.push(ClosedPopout { label, state });
                    break None;
                }
                CloseStep::Kept => break Some("kept"),
                CloseStep::Stuck => break Some("stuck"),
            }
        };
        if let Some(outcome) = outcome {
            return Ok(ClosePopoutsResult { outcome, closed });
        }
    }
    Ok(ClosePopoutsResult {
        outcome: "closed",
        closed,
    })
}

/// A closing pop-out says how it is getting on.
#[tauri::command]
pub fn popout_close_reply(reply: CloseReply, webview: Webview, state: State<'_, AppState>) {
    state.popouts.reply(webview.label(), reply, Instant::now());
}

/// A pop-out's tabs changed, or it is about to close: tell the owner, which
/// writes the layout file.
///
/// `async`: the window getters wait for the main thread.
#[tauri::command]
pub async fn popout_report(
    tree: serde_json::Value,
    app: AppHandle,
    webview: Webview,
    state: State<'_, AppState>,
) -> Result<(), VaultError> {
    let label = webview.label().to_owned();
    let Some(owner) = state.popouts.owner(&label) else {
        return Ok(());
    };
    let window = webview.window();
    let maximized = window.is_maximized().unwrap_or(false);
    let bounds = if maximized || window.is_minimized().unwrap_or(false) {
        None
    } else {
        logical_bounds(&window)
    };
    let report = PopoutState {
        tree,
        bounds,
        maximized,
    };
    if let Some(state) = state.popouts.report(&label, report) {
        let payload = ClosedPopout {
            label,
            state: Some(state),
        };
        let _ = crate::session::emit_to_window(&app, &owner, "popout://changed", payload);
    }
    Ok(())
}

/// Outer position and inner size, the pair `open_floating_leaf` takes.
fn logical_bounds(window: &tauri::Window) -> Option<Bounds> {
    let scale = window.scale_factor().ok()?;
    let pos = window.outer_position().ok()?.to_logical::<f64>(scale);
    let size = window.inner_size().ok()?.to_logical::<f64>(scale);
    Some(Bounds {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}
