//! CLI socket daemon + wire framing + OS integration (EH-0006).
//!
//! The pure dispatch core lives in [`crate::cli`]; this module owns the I/O:
//! the tokio socket server (Unix domain socket / Windows named pipe), the
//! `{argv, tty, cwd}` wire-framing protocol with a 5-second handshake timeout,
//! the `register-cli` OS-installer command, and the bridge from `AppHandle`
//! to the [`cli::CliEmitter`] trait.
//!
//! ## Runtime isolation
//! The daemon runs on its **own** `tokio::runtime::Runtime` spawned in a
//! dedicated OS thread ("jasper-cli-daemon"). This is deliberate: Tauri owns
//! its internal tokio runtime, and running an extra async server on it would
//! couple lifetimes and complicate shutdown. A private runtime per daemon is
//! the same isolation strategy `FsioWorker` uses (its own `std::thread`).

use crate::AppState;
#[cfg(unix)]
use std::path::PathBuf;
use tauri::{Runtime, State};

/// Autocomplete candidate compiler for the interactive TUI (EH-0010).
pub mod completions;
/// The background daemon loop that listens on Unix domain sockets / Windows named pipes.
pub mod daemon;
/// Wire framing protocol parsing and header handling.
pub mod framing;
/// Executes CLI vault verbs through the GUI's mutation path.
pub mod ops_exec;
/// Path helpers for sockets and named pipes.
pub mod paths;
/// Pure interactive-TUI state machine (line buffer, key decoder, ANSI
/// render helpers) — no I/O, see module docs.
pub mod tui;
/// `register-cli` on Windows: the user PATH in the registry.
mod win_path;

#[cfg(windows)]
use win_path::register as register_cli_for_platform;

#[cfg(test)]
mod tests;

// Re-exports
pub use daemon::{AppEmitter, CliDaemon, HANDSHAKE_TIMEOUT};
pub use framing::{read_header, FramingError, WireHeader};
pub use paths::socket_path;

// ── register-cli command ────────────────────────────────

/// `register-cli` Tauri command: install a `jasper` launcher on the user's PATH.
/// - macOS/Linux: symlink `/usr/local/bin/jasper` → the running executable,
///   falling back to `~/.local/bin/jasper` when `/usr/local/bin` isn't writable
///   (the default on modern macOS).
/// - Windows: adds the executable's directory to the current user's PATH
///   (`HKCU\Environment`) and broadcasts `WM_SETTINGCHANGE` so a freshly
///   opened terminal picks it up without a logout (`win_path.rs`). Never run
///   on a real Windows host yet, only compile-checked.
#[tauri::command]
pub fn register_cli<R: Runtime>(_app: tauri::AppHandle<R>) -> Result<String, String> {
    // Tauri's PathResolver doesn't expose current_exe; std::env does, and the
    // running executable is exactly what we want to symlink onto the PATH.
    let exe = std::env::current_exe().map_err(|e| format!("resolve current exe: {e}"))?;
    // Refuse if the running binary isn't named "jasper" (so a dev build doesn't
    // shadow a real install). The card checks argv0 basename; the exe path is
    // more reliable here.
    let is_jasper = exe
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n == "jasper" || n.starts_with("jasper"))
        .unwrap_or(false);
    if !is_jasper {
        return Err(format!(
            "refusing to install: executable is not named 'jasper' (got {:?})",
            exe.file_name()
        ));
    }

    register_cli_for_platform(&exe)
}

#[cfg(unix)]
fn register_cli_for_platform(exe: &std::path::Path) -> Result<String, String> {
    // Try /usr/local/bin first (system-wide, may need sudo on modern macOS).
    let primary = PathBuf::from("/usr/local/bin/jasper");
    // create_dir_all is a no-op if the dir exists; we only proceed if the dir
    // is at least creatable (i.e. writable, roughly).
    if std::fs::create_dir_all("/usr/local/bin").is_ok() {
        if let Err(e) = install_symlink(exe, &primary) {
            eprintln!("[register_cli] /usr/local/bin symlink failed: {e}");
        } else {
            return Ok(primary.to_string_lossy().into_owned());
        }
    }
    // Fall back to ~/.local/bin/jasper (user-local, no sudo).
    let home = std::env::var("HOME").map_err(|_| "$HOME is not set".to_owned())?;
    let fallback = PathBuf::from(&home).join(".local/bin/jasper");
    std::fs::create_dir_all(fallback.parent().unwrap())
        .map_err(|e| format!("create ~/.local/bin: {e}"))?;
    install_symlink(exe, &fallback)?;
    Ok(format!(
        "{} (note: add ~/.local/bin to your PATH if it isn't already)",
        fallback.display()
    ))
}

/// Replace `target` with a symlink to `exe`. Refuses to delete an existing
/// non-symlink file (e.g. a Homebrew-managed binary) to avoid data loss (#35).
#[cfg(unix)]
fn install_symlink(exe: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    use std::os::unix::fs::symlink;
    if target.exists() {
        let meta = target
            .symlink_metadata()
            .map_err(|e| format!("stat {target:?}: {e}"))?;
        if !meta.is_symlink() {
            return Err(format!(
                "{target:?} already exists and is not a symlink — refusing to replace it.\n\
                 Remove or rename it manually if you want Jasper to take this path."
            ));
        }
        // Existing symlink: check it points at a Jasper binary before replacing.
        match std::fs::read_link(target) {
            Ok(old) => {
                let is_jasper = old
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n == "jasper" || n.starts_with("jasper"))
                    .unwrap_or(false);
                if !is_jasper {
                    return Err(format!(
                        "{target:?} is a symlink pointing at {old:?}, not a Jasper binary.\n\
                         Remove it manually if you want Jasper to take this path."
                    ));
                }
            }
            Err(e) => {
                return Err(format!("read_link {target:?}: {e}"));
            }
        }
    }
    // Remove the existing symlink (or stale file we already validated).
    if target.exists() {
        let _ = std::fs::remove_file(target);
    }
    symlink(exe, target).map_err(|e| format!("symlink {target:?}: {e}"))?;
    Ok(())
}

/// Drain and return any CLI events resolved from this process's own cold-start
/// argv (see `dispatch_own_argv_on_cold_start` in lib.rs) — a pull instead of
/// a push, so it can't race the frontend's listener registration on startup.
/// Each `(name, payload)` pair mirrors exactly what a live `cli://...` event
/// carries (payload is the same JSON-encoded string); the frontend parses and
/// replays them through the same handlers used for the live event listeners.
///
/// Also drains OS-originated "open external file" events queued for THIS
/// window (only the primary window receives them; draining marks it ready for
/// live delivery). They use the same `cli://open-vault`/`cli://open-file`
/// shape, so the frontend replays them through the same handlers.
#[tauri::command]
pub fn take_pending_cli_events(
    state: State<AppState>,
    window: tauri::WebviewWindow,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> =
        std::mem::take(&mut *state.pending_cli_events.lock().unwrap())
            .into_iter()
            .map(|(name, payload)| (name.to_string(), payload))
            .collect();
    use tauri::Manager as _;
    out.extend(crate::commands::external_open::drain_external_for(
        window.app_handle(),
        &state,
        window.label(),
    ));
    out
}
