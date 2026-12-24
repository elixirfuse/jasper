//! Self-updater command surface (EH-0010, TODO.md §17).
//!
//! Thin wrapper over `tauri-plugin-updater`'s check/download/install flow.
//! Signature verification is NOT reimplemented here: `Update::download`
//! minisign-verifies the downloaded bytes against `plugins.updater.pubkey`
//! (`tauri.conf.json`) and returns `Err` instead of the bytes on a mismatch,
//! and `Update::install` verifies them again. The bytes never leave this
//! module, so the page cannot offer others.
//!
//! Download and install are two commands because installing ends the app (on
//! Windows inside `install()` itself) and the windows save in between: text
//! typed during the download would be lost otherwise (`core/updater.js`).
//!
//! ## Window gating (2026-07-09 hardening pass)
//!
//! Every command here rejects any window whose label starts with `floating-`
//! — those windows are user-created pop-outs that shouldn't control the app's
//! update lifecycle. `download_update` and `install_update` additionally
//! require the `main` window. The frontend only calls it from
//! the update dialog, but that is NOT an enforced user gesture: plugins share
//! the main webview's IPC and can invoke `check_for_update` then
//! `install_update` directly. What bounds that is minisign verification
//! (only a correctly signed release installs) plus the restart. Gating install
//! behind a native Rust dialog, as `import_run` does, would close it.

use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use tauri::{AppHandle, WebviewWindow};
use tauri_plugin_updater::{Update, UpdaterExt};

/// An update found by a check, and its verified package once downloaded.
struct Pending {
    update: Update,
    package: Option<Vec<u8>>,
}

/// The most recently checked-for update per window, awaiting the follow-up
/// `download_update` and `install_update` calls. Process-lifetime storage (mirrors
/// `commands::window::floating_subtrees`'s pattern) rather than a field on
/// `AppState`: it is transient boot/session data, never persisted vault
/// state. Keyed by the calling window's label because Jasper is multi-window
/// on ONE OS process — a single shared slot lets two windows racing
/// check/install collide (one window installs the update another just
/// checked, or gets "no pending update" when the other consumed the slot).
/// Per-label entries isolate each window's check->install handshake.
fn pending_update() -> &'static Mutex<HashMap<String, Pending>> {
    static SLOT: OnceLock<Mutex<HashMap<String, Pending>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drop a window's stashed `Update` handle when the window closes. A window that
/// checks for an update then closes without installing (and without a later
/// `None`-returning re-check) would otherwise leak the handle for the process
/// lifetime. Called from the global `WindowEvent::Destroyed` handler in `lib.rs`.
pub fn forget_pending_update(label: &str) {
    pending_update()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(label);
}

/// Metadata about an available update, handed to the frontend so it can
/// show a "update available" prompt before the (potentially large) package
/// is downloaded.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    pub date: Option<String>,
}

/// Reject updater commands from windows that shouldn't control the
/// app's update lifecycle. `floating-*` windows are user-created pop-outs;
/// `download_update` and `install_update` additionally gate on `main` only.
fn guard_updater_window(window: &WebviewWindow, install: bool) -> Result<(), String> {
    let label = window.label();
    if label.starts_with("floating-") || label.starts_with("plugin-trust-") {
        return Err(format!(
            "updater commands are not available from secondary windows (got '{label}')"
        ));
    }
    // Installing requires the main window: a user must confirm it through
    // the main UI, not from a secondary view.
    if install && label != "main" {
        return Err(format!(
            "an update can only be installed from the main window (got '{label}')"
        ));
    }
    Ok(())
}

/// Returns true when an automatic startup check should be skipped because
/// the user disabled automatic updates (`update_disabled == true`). Manual
/// checks (`auto_check == false`) always proceed.
pub(crate) fn should_skip_auto_update(update_disabled: bool, auto_check: bool) -> bool {
    update_disabled && auto_check
}

/// True when `plugins.updater.pubkey` is missing, empty, or still the
/// `PLACEHOLDER_...` value `tauri.conf.json` had before the first key. Automatic startup
/// checks are skipped in that state: with no real signing key and no published
/// `latest.json`, they would make a request on every launch that can never
/// succeed. Manual checks still run so the failure stays visible.
pub(crate) fn updater_key_is_placeholder(pubkey: Option<&str>) -> bool {
    pubkey
        .map(str::trim)
        .is_none_or(|k| k.is_empty() || k.starts_with("PLACEHOLDER"))
}

/// Ask the configured update endpoint whether a newer signed release exists.
/// Returns `None` when already up to date (or when `auto_check` is true and
/// `update_disabled` is enabled in global config). On `Some`, stashes the `Update`
/// handle under the calling window's label for a subsequent
/// [`download_update`] call from that same window — checking again before
/// installing simply replaces that window's stashed handle. `None` clears
/// any stale handle the window previously stashed.
#[tauri::command]
pub async fn check_for_update(
    app: AppHandle,
    window: WebviewWindow,
    state: tauri::State<'_, crate::AppState>,
    auto_check: Option<bool>,
) -> Result<Option<UpdateInfo>, String> {
    guard_updater_window(&window, false)?;

    let update_disabled = {
        let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.update_disabled
    };
    let auto_check = auto_check.unwrap_or(false);
    if should_skip_auto_update(update_disabled, auto_check) {
        return Ok(None);
    }
    if auto_check {
        let pubkey = app
            .config()
            .plugins
            .0
            .get("updater")
            .and_then(|u| u.get("pubkey"))
            .and_then(|k| k.as_str());
        if updater_key_is_placeholder(pubkey) {
            return Ok(None);
        }
    }

    let update = app
        .updater()
        .map_err(|e| e.to_string())?
        .check()
        .await
        .map_err(|e| e.to_string())?;

    let info = update.as_ref().map(|u| UpdateInfo {
        version: u.version.clone(),
        current_version: u.current_version.clone(),
        notes: u.body.clone(),
        date: u.date.map(|d| d.to_string()),
    });

    let mut slot = pending_update().lock().unwrap_or_else(|e| e.into_inner());
    match update {
        Some(u) => {
            slot.insert(
                window.label().to_string(),
                Pending {
                    update: u,
                    package: None,
                },
            );
        }
        None => {
            slot.remove(window.label());
        }
    }
    Ok(info)
}

/// Download the update previously found by [`check_for_update`] in the calling
/// window and keep the verified package for [`install_update`]. `Err("no
/// pending update")` if that window found none: a check from a different window
/// does not satisfy this one. Every other error (network failure, non-2xx
/// response, a signature that doesn't verify against the embedded pubkey)
/// keeps nothing. A package that is already here is not fetched again.
#[tauri::command]
pub async fn download_update(window: WebviewWindow) -> Result<(), String> {
    guard_updater_window(&window, true)?;

    let update = {
        let slot = pending_update().lock().unwrap_or_else(|e| e.into_inner());
        let pending = slot.get(window.label()).ok_or("no pending update")?;
        if pending.package.is_some() {
            return Ok(());
        }
        pending.update.clone()
    };
    let package = update
        .download(|_chunk_len, _content_len| {}, || {})
        .await
        .map_err(|e| e.to_string())?;

    let mut slot = pending_update().lock().unwrap_or_else(|e| e.into_inner());
    // A check made meanwhile may have found another release.
    match slot.get_mut(window.label()) {
        Some(p) if p.update.signature == update.signature => p.package = Some(package),
        _ => return Err("the update changed while it was downloaded".into()),
    }
    Ok(())
}

/// Install the package [`download_update`] fetched and restart. The app ends
/// here without asking any window to save: the caller has done that.
///
/// This command can only be called from the `main` window — floating windows
/// and other contexts are rejected before the pending-update lookup, so
/// a check from `main` can't be consumed by a floating window.
#[tauri::command]
pub async fn install_update(app: AppHandle, window: WebviewWindow) -> Result<(), String> {
    guard_updater_window(&window, true)?;

    let pending = pending_update()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(window.label())
        .ok_or("no pending update")?;
    let package = pending.package.ok_or("the update is not downloaded")?;
    pending.update.install(package).map_err(|e| e.to_string())?;

    app.restart();
}

#[cfg(test)]
mod tests {
    use super::{should_skip_auto_update, updater_key_is_placeholder};

    #[test]
    fn placeholder_or_missing_pubkey_blocks_auto_check() {
        assert!(updater_key_is_placeholder(None));
        assert!(updater_key_is_placeholder(Some("  ")));
        assert!(updater_key_is_placeholder(Some(
            "PLACEHOLDER_NOT_A_REAL_KEY__replace_with_output_of__cargo_tauri_signer_generate__before_any_release_build"
        )));
        assert!(!updater_key_is_placeholder(Some(
            "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWdu"
        )));
    }

    #[test]
    fn skips_only_when_auto_check_and_disabled() {
        assert!(should_skip_auto_update(true, true));
        assert!(!should_skip_auto_update(true, false));
        assert!(!should_skip_auto_update(false, true));
        assert!(!should_skip_auto_update(false, false));
    }
}
