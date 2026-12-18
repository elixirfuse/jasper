//! Quit from the app menu (Cmd+Q on macOS) through each window's close path.
//!
//! Tauri's default macOS menu uses the predefined Quit item, which sends
//! `terminate:` to NSApp. tao answers with `applicationWillTerminate` and the
//! event loop ends: no window gets `CloseRequested` or `Destroyed`, and no
//! `RunEvent::ExitRequested` is raised (tao 0.38 / tauri-runtime-wry 2.13, by
//! source reading). So neither the frontend's close handler (which writes
//! pending note, canvas and workspace saves) nor `retire_session` (the Rust
//! side `.jasper` flushes) ran, and the last edits were lost on every Cmd+Q.
//!
//! The menu's Quit is swapped for an item of our own that asks every
//! top-level window to close. Each runs its normal close path (flush, then
//! `destroy`); the last one to go ends the app (`ExitRequested`). Windows
//! asked to close this way keep their vault's `open` flag even while other
//! windows are still open, so the next launch reopens all of them.
//!
//! Not covered: Quit from the Dock and logout / shutdown still send
//! `terminate:` directly, and tao has no `applicationShouldTerminate` hook.

#[cfg(target_os = "macos")]
use tauri::{AppHandle, Manager, Runtime};

#[cfg(target_os = "macos")]
use crate::AppState;

/// Menu id of the replacement Quit item.
#[cfg(target_os = "macos")]
pub(crate) const QUIT_MENU_ID: &str = "jasper-quit";

/// Windows Quit asks to close: every top-level window. A floating pop-out is
/// closed by its owner's `Destroyed` handler, after the owner has flushed.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn quit_targets<'a>(labels: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    labels
        .into_iter()
        .filter(|l| !l.starts_with("floating-") && !l.starts_with("plugin-trust-"))
        .map(str::to_owned)
        .collect()
}

/// Whether a destroyed window's vault stays registered as `open` (reopened on
/// the next launch): the app is exiting, it was the last top-level window, or
/// it closed because of Quit.
pub(crate) fn keeps_vault_open(exiting: bool, other_windows: bool, quit_requested: bool) -> bool {
    exiting || !other_windows || quit_requested
}

/// Handle the replacement Quit item: close every top-level window through its
/// own close path. A window whose user keeps unsaved text (the frontend's
/// discard prompt) stays open, and the app with it.
#[cfg(target_os = "macos")]
pub(crate) fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let windows = app.webview_windows();
    let targets = quit_targets(windows.keys().map(String::as_str));
    if targets.is_empty() {
        app.exit(0);
        return;
    }
    if let Some(state) = app.try_state::<AppState>() {
        state.mark_quit_requested(&targets);
    }
    // Cancel any open plugin trust prompt so quit never stalls waiting on it.
    for (label, w) in &windows {
        if label.starts_with("plugin-trust-") {
            let _ = w.close();
        }
    }
    for label in &targets {
        if let Some(w) = windows.get(label) {
            if let Err(e) = w.close() {
                eprintln!("[quit] close {label} failed: {e:?}");
            }
        }
    }
}

/// Tauri's default menu with its Quit item replaced by [`QUIT_MENU_ID`].
/// Falls back to the unchanged default menu if the app submenu does not end
/// in the predefined Quit item (a Tauri change), so the app still has a Quit.
#[cfg(target_os = "macos")]
pub(crate) fn app_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{Menu, MenuItem, MenuItemKind};

    let menu = Menu::default(app)?;
    let Some(first) = menu.items()?.into_iter().next() else {
        return Ok(menu);
    };
    let Some(app_menu) = first.as_submenu() else {
        return Ok(menu);
    };
    let items = app_menu.items()?;
    let Some(MenuItemKind::Predefined(quit)) = items.last() else {
        eprintln!("[quit] app menu has no trailing Quit item; keeping the default");
        return Ok(menu);
    };
    let text = quit.text()?;
    if !text.starts_with("Quit") {
        eprintln!("[quit] last app menu item is {text:?}, not Quit; keeping the default");
        return Ok(menu);
    }
    let ours = MenuItem::with_id(app, QUIT_MENU_ID, &text, true, Some("CmdOrCtrl+Q"))?;
    app_menu.remove_at(items.len() - 1)?;
    app_menu.append(&ours)?;
    Ok(menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quit_closes_top_level_windows_only() {
        let got = quit_targets([
            "main",
            "floating-1",
            "plugin-trust-abc",
            "vault-2",
            "starter",
        ]);
        assert_eq!(got, ["main", "vault-2", "starter"]);
    }

    #[test]
    fn a_window_closed_by_quit_keeps_its_vault_open() {
        // Cmd+Q with two vault windows: the first to close still has another
        // window open, and must not lose its reopen flag.
        assert!(keeps_vault_open(false, true, true));
        // Closing just this window while others stay open: the user closed
        // this vault, so it does not reopen.
        assert!(!keeps_vault_open(false, true, false));
        assert!(keeps_vault_open(false, false, false));
        assert!(keeps_vault_open(true, true, false));
    }
}
