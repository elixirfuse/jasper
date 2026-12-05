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
///   opened terminal picks it up without a logout. Implemented but only
///   compile-checked cross-target so far — see the manual residual note on
///   card EH-0012 for the outstanding real-Windows-host verification.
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

/// Returns `true` if `dir` is not already present as an entry in `existing_path`
/// (a `;`-separated Windows `User PATH` value). Comparison is case-insensitive
/// and tolerates a trailing `\` or `/` on either side, matching how Windows
/// treats PATH entries. Deliberately free of `#[cfg(windows)]` so it can be
/// unit-tested on Linux CI even though its only caller is the Windows branch
/// of `register_cli_for_platform`.
#[cfg_attr(not(windows), allow(dead_code))] // only consumed by the #[cfg(windows)] branch on non-Windows builds
fn path_needs_entry(existing_path: &str, dir: &str) -> bool {
    let dir_norm = dir.trim_end_matches(['\\', '/']);
    !existing_path
        .split(';')
        .map(|entry| entry.trim().trim_end_matches(['\\', '/']))
        .any(|entry| entry.eq_ignore_ascii_case(dir_norm))
}

/// Adds `exe`'s parent directory to the current user's PATH (`HKCU\Environment`)
/// and notifies the shell so a freshly-opened terminal picks it up without a
/// logout. Uses the bundled `reg.exe` CLI for the registry read/write (rather
/// than pulling in a registry crate — this is a single infrequent call, not
/// worth a new dependency) and a raw `user32.dll` FFI call for the
/// `WM_SETTINGCHANGE` broadcast (the one Win32 API this needs has no CLI
/// equivalent; declaring the single signature by hand avoids a `windows-sys`
/// dependency for one function).
#[cfg(windows)]
fn register_cli_for_platform(exe: &std::path::Path) -> Result<String, String> {
    let dir = exe
        .parent()
        .ok_or_else(|| "executable has no parent directory".to_owned())?;
    let dir_str = dir.to_string_lossy().into_owned();

    let existing = read_user_path_registry()?;
    if !path_needs_entry(&existing, &dir_str) {
        return Ok(format!("{dir_str} is already on your User PATH"));
    }

    let updated = if existing.trim().is_empty() {
        dir_str.clone()
    } else {
        format!("{};{}", existing.trim_end_matches(';'), dir_str)
    };
    write_user_path_registry(&updated)?;
    broadcast_environment_change();

    Ok(format!(
        "{dir_str} added to your User PATH. Open a new terminal window for it to take effect."
    ))
}

/// Reads the raw `HKCU\Environment\Path` value via `reg query`. Returns an
/// empty string (not an error) when the value has never been set — Windows
/// treats an absent User PATH the same as an empty one.
#[cfg(windows)]
fn read_user_path_registry() -> Result<String, String> {
    let output = std::process::Command::new("reg")
        .args(["query", "HKCU\\Environment", "/v", "Path"])
        .output()
        .map_err(|e| format!("run reg query: {e}"))?;
    if !output.status.success() {
        return Ok(String::new());
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // Expected line shape: "    Path    REG_EXPAND_SZ    C:\Foo;C:\Bar"
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("Path") else {
            continue;
        };
        let rest = rest.trim_start();
        for reg_type in ["REG_EXPAND_SZ", "REG_SZ"] {
            if let Some(value) = rest.strip_prefix(reg_type) {
                return Ok(value.trim().to_owned());
            }
        }
    }
    Ok(String::new())
}

/// Writes `value` as `HKCU\Environment\Path` via `reg add /f`. Always writes
/// `REG_EXPAND_SZ` (the type Windows itself uses for User PATH) so any `%X%`
/// expansions already present in the existing value keep working.
#[cfg(windows)]
fn write_user_path_registry(value: &str) -> Result<(), String> {
    let status = std::process::Command::new("reg")
        .args([
            "add",
            "HKCU\\Environment",
            "/v",
            "Path",
            "/t",
            "REG_EXPAND_SZ",
            "/d",
            value,
            "/f",
        ])
        .status()
        .map_err(|e| format!("run reg add: {e}"))?;
    if !status.success() {
        return Err(format!("reg add exited with status {status}"));
    }
    Ok(())
}

/// Broadcasts `WM_SETTINGCHANGE` (lParam `"Environment"`) so already-running
/// processes that watch for it (Explorer, in particular) refresh their cached
/// environment block; new shells spawned after this call inherit the updated
/// PATH without requiring a full logout. Best-effort: a failure here just
/// means the user needs to log out/in for the PATH change to be picked up,
/// which is a pre-existing Windows limitation, not a bug in this call.
#[cfg(windows)]
fn broadcast_environment_change() {
    const HWND_BROADCAST: isize = 0xffff;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: *const u16,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }

    let param: Vec<u16> = "Environment\0".encode_utf16().collect();
    let mut result: usize = 0;
    // SAFETY: `param` is a live, NUL-terminated UTF-16 buffer for the
    // duration of the call; the call is fire-and-forget (return value and
    // `result` are intentionally unused) since this is a best-effort notify.
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            param.as_ptr(),
            SMTO_ABORTIFHUNG,
            5000,
            &mut result,
        );
    }
}
