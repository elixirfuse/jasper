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

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::cli::{self, parse_cli_args, CliEmitter, DispatchOutcome};
use crate::AppState;

/// Handshake timeout: a connection that doesn't send the JSON header within this
/// window is dropped (prevents stale/abandoned connections from locking a slot).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

// ── Wire header ─────────────────────────────────────────

/// The JSON header a CLI client sends as the first line of a connection
/// (card EH-0006, observed wire framing). `argv` includes the program name at
/// index 0; `tty` selects interactive vs non-interactive; `cwd` is the client's
/// working directory for vault resolution.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WireHeader {
    pub argv: Vec<String>,
    #[serde(default)]
    pub tty: bool,
    #[serde(default)]
    pub cwd: String,
}

/// Read the JSON header line from a connection. Reads byte-by-byte until the
/// first `\n`, then deserializes. The card's "unshift trailing bytes back onto
/// the stream" matters only for interactive stdin passthrough (deferred), so
/// here trailing bytes are simply discarded with a documented note.
pub async fn read_header<R>(reader: &mut R) -> Result<WireHeader, FramingError>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let n = reader.read(&mut byte).await.map_err(FramingError::Io)?;
        if n == 0 {
            // EOF before newline.
            if line.is_empty() {
                return Err(FramingError::Eof);
            }
            break; // tolerate a header sent without a trailing newline
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        // Bound the header at 64 KiB so a misbehaving client can't exhaust memory.
        if line.len() > 64 * 1024 {
            return Err(FramingError::HeaderTooLarge);
        }
    }
    // Trailing bytes after the newline are intentionally discarded: the
    // non-interactive path doesn't read stdin beyond the header. (When the
    // interactive TUI lands, this becomes a buffered-reader unshift.)
    let s = std::str::from_utf8(&line).map_err(|_| FramingError::NonUtf8)?;
    serde_json::from_str::<WireHeader>(s).map_err(|e| FramingError::InvalidJson(e.to_string()))
}

/// Wire-framing errors. `HandshakeTimeout` is produced by the caller wrapping
/// `read_header` in `tokio::time::timeout`.
#[derive(Debug)]
pub enum FramingError {
    Io(std::io::Error),
    Eof,
    NonUtf8,
    HeaderTooLarge,
    InvalidJson(String),
    HandshakeTimeout,
}

// ── Socket path ─────────────────────────────────────────

/// Resolve the socket/pipe address for this platform. Mirrors Obsidian's
/// selection (card EH-0006):
///   - macOS: `~/.jasper-cli.sock` (XDG_RUNTIME_DIR skipped on darwin).
///   - Linux: `$XDG_RUNTIME_DIR/.jasper-cli.sock`, falling back to `~/.jasper-cli.sock`.
///   - Windows: `\\.\pipe\jasper-cli-<username>`.
pub fn socket_path() -> PathBuf {
    socket_path_for_platform()
}

#[cfg(windows)]
fn socket_path_for_platform() -> PathBuf {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "default".to_owned());
    PathBuf::from(format!(r"\\.\pipe\jasper-cli-{user}"))
}

#[cfg(target_os = "macos")]
fn socket_path_for_platform() -> PathBuf {
    // macOS: skip XDG_RUNTIME_DIR (matches Obsidian's darwin branch).
    home_dir_path(".jasper-cli.sock")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn socket_path_for_platform() -> PathBuf {
    // Linux: XDG_RUNTIME_DIR first, then home.
    if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join(".jasper-cli.sock");
        }
    }
    home_dir_path(".jasper-cli.sock")
}

/// `~/.jasper-cli.sock` resolved from `$HOME`. Falls back to a literal `~`
/// (the daemon will surface a clear bind error if HOME is unset).
fn home_dir_path(name: &str) -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "~".to_owned());
    PathBuf::from(home).join(name)
}

// ── AppHandle → CliEmitter bridge ───────────────────────

/// Emit events to the frontend via a real `AppHandle`. The daemon holds an
/// `Arc<AppEmitter<R>>` so the tokio task can emit without borrowing the handle.
pub struct AppEmitter<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> AppEmitter<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }
}

impl<R: Runtime> CliEmitter for AppEmitter<R> {
    fn emit(&self, name: &str, payload: &str) {
        // The dispatch payloads are JSON strings; re-parse to emit as a real
        // JSON value so the frontend gets an object, not a string-of-JSON.
        let value: serde_json::Value =
            serde_json::from_str(payload).unwrap_or(serde_json::Value::String(payload.to_owned()));
        if let Err(e) = self.app.emit(name, value) {
            eprintln!("[cli] emit {name} failed: {e:?}");
        }
    }
}

// ── Daemon ──────────────────────────────────────────────

/// Owns the daemon's OS thread + private tokio runtime. Dropping it shuts the
/// daemon down (bounded join, mirroring `FsioWorker::Drop`).
pub struct CliDaemon {
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl CliDaemon {
    /// Spawn the daemon. Returns `Err` with a human-readable message if the
    /// socket can't be bound (e.g. the path is unwritable). Non-fatal: the
    /// caller logs and continues without a daemon.
    pub fn spawn<R: Runtime>(app: AppHandle<R>) -> Result<Self, String> {
        let emitter = Arc::new(AppEmitter::new(app.clone()));
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

        let join = std::thread::Builder::new()
            .name("jasper-cli-daemon".into())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        eprintln!("[cli] tokio runtime build failed: {e:?}");
                        return;
                    }
                };
                runtime.block_on(daemon_main(app, emitter, shutdown_rx));
            })
            .map_err(|e| format!("spawn cli daemon thread: {e}"))?;

        Ok(Self {
            shutdown: Some(shutdown_tx),
            join: Some(join),
        })
    }
}

impl Drop for CliDaemon {
    fn drop(&mut self) {
        // Signal the daemon's accept loop to exit, then bounded-join the thread.
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(join) = self.join.take() {
            // Bounded wait: a wedged accept loop shouldn't hang app shutdown.
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new()
                .name("jasper-cli-daemon-join".into())
                .spawn(move || {
                    let _ = join.join();
                    let _ = done_tx.send(());
                });
            let _ = done_rx.recv_timeout(Duration::from_secs(2));
        }
    }
}

/// The daemon's async entry: bind the listener and accept connections until the
/// shutdown signal fires.
#[cfg(unix)]
async fn daemon_main<R: Runtime>(
    app: AppHandle<R>,
    emitter: Arc<AppEmitter<R>>,
    shutdown: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::net::UnixListener;

    let path = socket_path();
    // Unlink a stale socket before binding (card EH-0006).
    let _ = std::fs::remove_file(&path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let listener = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[cli] socket bind {:?} failed: {e:?}", path);
            return;
        }
    };
    eprintln!("[cli] daemon listening on {:?}", path);

    tokio::select! {
        // Accept loop: each connection spawns a task.
        _ = async {
            loop {
                match listener.accept().await {
                    Ok((stream, _peer)) => {
                        let app = app.clone();
                        let emitter = Arc::clone(&emitter);
                        tokio::spawn(async move {
                            handle_connection(stream, app, emitter).await;
                        });
                    }
                    Err(e) => {
                        eprintln!("[cli] accept error: {e:?}");
                        // Brief backoff before retrying to avoid a tight loop.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                }
            }
        } => {},
        _ = shutdown => {
            eprintln!("[cli] daemon shutting down");
        }
    }
    // Clean up the socket file on shutdown.
    let _ = std::fs::remove_file(&path);
}

/// Windows named-pipe variant. Uses a per-connection server instance (the
/// standard tokio named-pipe pattern). Compiled only on Windows.
#[cfg(windows)]
async fn daemon_main<R: Runtime>(
    app: AppHandle<R>,
    emitter: Arc<AppEmitter<R>>,
    mut shutdown: tokio::sync::oneshot::Receiver<()>,
) {
    use tokio::net::windows::named_pipe::ServerOptions;
    let pipe_name = socket_path().to_string_lossy().into_owned();
    eprintln!("[cli] daemon listening on {pipe_name}");
    loop {
        let server = match ServerOptions::new()
            .first_pipe_instance(false)
            .create(&pipe_name)
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("[cli] pipe create failed: {e:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        // Race connect against shutdown.
        tokio::select! {
            res = server.connect() => {
                if let Err(e) = res {
                    eprintln!("[cli] pipe connect failed: {e:?}");
                    continue;
                }
                let app = app.clone();
                let emitter = Arc::clone(&emitter);
                tokio::spawn(async move { handle_connection(server, app, emitter).await; });
            }
            _ = &mut shutdown => {
                eprintln!("[cli] daemon shutting down");
                return;
            }
        }
    }
}

/// Handle one connection: read the header (5s timeout), dispatch, write the
/// result line, close. Used for both Unix and Windows streams (generic over
/// `AsyncRead + AsyncWrite`).
async fn handle_connection<S, R>(mut stream: S, app: AppHandle<R>, emitter: Arc<AppEmitter<R>>)
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    R: Runtime,
{
    use tokio::io::AsyncWriteExt;

    // Read the header with a 5-second handshake timeout.
    let header = match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_header(&mut stream)).await {
        Ok(Ok(h)) => h,
        Ok(Err(FramingError::HandshakeTimeout)) => {
            let _ = stream.write_all(b"error: handshake timeout\n").await;
            return;
        }
        Ok(Err(e)) => {
            let msg = format!("error: invalid header ({})\n", framing_err_msg(&e));
            let _ = stream.write_all(msg.as_bytes()).await;
            return;
        }
        Err(_) => {
            let _ = stream.write_all(b"error: handshake timeout\n").await;
            return;
        }
    };

    // Gate: refuse when the global `cli` flag is off (card EH-0006 @1850).
    let cli_enabled = app
        .try_state::<AppState>()
        .map(|s| s.config.lock().unwrap().cli)
        .unwrap_or(false);
    if !cli_enabled {
        let _ = stream
            .write_all(b"Command line interface is not enabled. Turn it on in Settings > General > Advanced.\n")
            .await;
        return;
    }

    // Resolve + dispatch against the live vault registry.
    let outcome = {
        let state = app.try_state::<AppState>();
        let Some(state) = state else {
            let _ = stream.write_all(b"error: app state unavailable\n").await;
            return;
        };
        let cfg = state.config.lock().unwrap().clone();
        let active_id = state.active_vault_id.lock().unwrap().clone();
        let request = parse_cli_args(&header.argv, header.tty);
        cli::dispatch_request(&cfg, &request, &header.cwd, active_id.as_deref())
    };

    let reply = match outcome {
        DispatchOutcome::Events(events) => {
            for (name, payload) in &events {
                CliEmitter::emit(emitter.as_ref(), name, payload);
            }
            // Best-effort: focus the main window so the user sees the result.
            #[cfg(desktop)]
            {
                use tauri::Manager as _;
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                }
            }
            format!("ok: {} event(s) dispatched\n", events.len())
        }
        DispatchOutcome::Message(m) => format!("{}\n", m),
    };
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Human-readable summary of a [`FramingError`] for the error reply.
fn framing_err_msg(e: &FramingError) -> &'static str {
    match e {
        FramingError::Io(_) => "connection read failed",
        FramingError::Eof => "connection closed before header",
        FramingError::NonUtf8 => "header was not valid UTF-8",
        FramingError::HeaderTooLarge => "header exceeded 64 KiB",
        FramingError::InvalidJson(_) => "header was not valid JSON",
        FramingError::HandshakeTimeout => "handshake timeout",
    }
}

// ── register-cli command ────────────────────────────────

/// `register-cli` Tauri command: install a `jasper` launcher on the user's PATH.
/// - macOS/Linux: symlink `/usr/local/bin/jasper` → the running executable,
///   falling back to `~/.local/bin/jasper` when `/usr/local/bin` isn't writable
///   (the default on modern macOS).
/// - Windows: not yet auto-installed (the User PATH registry write needs testing
///   on a real Windows host); returns a documented manual-install message.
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
    use std::os::unix::fs::symlink;
    // Try /usr/local/bin first (system-wide, may need sudo on modern macOS).
    let primary = PathBuf::from("/usr/local/bin/jasper");
    // create_dir_all is a no-op if the dir exists; we only proceed if the dir
    // is at least creatable (i.e. writable, roughly).
    if std::fs::create_dir_all("/usr/local/bin").is_ok() {
        // Check writability by attempting to (re)create the symlink.
        let _ = std::fs::remove_file(&primary);
        if symlink(exe, &primary).is_ok() {
            return Ok(primary.to_string_lossy().into_owned());
        }
    }
    // Fall back to ~/.local/bin/jasper (user-local, no sudo).
    let home = std::env::var("HOME").map_err(|_| "$HOME is not set".to_owned())?;
    let fallback = PathBuf::from(&home).join(".local/bin/jasper");
    std::fs::create_dir_all(fallback.parent().unwrap())
        .map_err(|e| format!("create ~/.local/bin: {e}"))?;
    let _ = std::fs::remove_file(&fallback);
    symlink(exe, &fallback).map_err(|e| format!("symlink {fallback:?}: {e}"))?;
    Ok(format!(
        "{} (note: add ~/.local/bin to your PATH if it isn't already)",
        fallback.display()
    ))
}

/// Drain and return any CLI events resolved from this process's own cold-start
/// argv (see `dispatch_own_argv_on_cold_start` in lib.rs) — a pull instead of
/// a push, so it can't race the frontend's listener registration on startup.
/// Each `(name, payload)` pair mirrors exactly what a live `cli://...` event
/// carries (payload is the same JSON-encoded string); the frontend parses and
/// replays them through the same handlers used for the live event listeners.
#[tauri::command]
pub fn take_pending_cli_events(state: State<AppState>) -> Vec<(String, String)> {
    std::mem::take(&mut *state.pending_cli_events.lock().unwrap())
        .into_iter()
        .map(|(name, payload)| (name.to_string(), payload))
        .collect()
}

#[cfg(windows)]
fn register_cli_for_platform(exe: &std::path::Path) -> Result<String, String> {
    // Updating the User PATH registry value needs careful testing on Windows;
    // for now, return a documented manual step.
    Ok(format!(
        "Windows CLI install is not automated yet. Add the Jasper folder to your \
         User PATH manually:\n  {}",
        exe.parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default()
    ))
}

// ── Tests (pure pieces; socket round-trip lives in cli_integration.rs) ──
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_header_round_trips() {
        let h = WireHeader {
            argv: vec!["jasper".into(), "file=Welcome.md".into()],
            tty: false,
            cwd: "/tmp".into(),
        };
        let s = serde_json::to_string(&h).unwrap();
        let back: WireHeader = serde_json::from_str(&s).unwrap();
        assert_eq!(back.argv, h.argv);
        assert!(!back.tty);
        assert_eq!(back.cwd, "/tmp");
    }

    #[test]
    fn wire_header_defaults_missing_fields() {
        // Forward-compat: tty/cwd default when absent.
        let h: WireHeader = serde_json::from_str(r#"{"argv":["jasper"]}"#).unwrap();
        assert_eq!(h.argv, vec!["jasper".to_owned()]);
        assert!(!h.tty);
        assert_eq!(h.cwd, "");
    }

    #[cfg(unix)]
    #[test]
    fn socket_path_is_under_home_or_xdg() {
        let p = socket_path();
        let s = p.to_string_lossy();
        // On macOS it must be under HOME and skip XDG.
        #[cfg(target_os = "macos")]
        {
            let home = std::env::var("HOME").unwrap_or_default();
            assert!(s.starts_with(&home), "macOS socket must be under HOME: {s}");
            assert!(s.ends_with(".jasper-cli.sock"));
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(s.ends_with(".jasper-cli.sock"));
        }
    }

    #[tokio::test]
    async fn read_header_parses_one_line() {
        let payload = b"{\"argv\":[\"jasper\",\"file=x.md\"],\"tty\":false,\"cwd\":\"/tmp\"}\n";
        let mut cursor = std::io::Cursor::new(payload.to_vec());
        let h = read_header(&mut cursor).await.unwrap();
        assert_eq!(h.argv, vec!["jasper".to_owned(), "file=x.md".into()]);
        assert_eq!(h.cwd, "/tmp");
    }

    #[tokio::test]
    async fn read_header_eof_before_newline_is_err() {
        let mut cursor = std::io::Cursor::new(Vec::<u8>::new());
        let r = read_header(&mut cursor).await;
        assert!(matches!(r, Err(FramingError::Eof)));
    }

    #[tokio::test]
    async fn read_header_non_utf8_is_err() {
        // 0xff is invalid UTF-8.
        let payload = b"\xff\n";
        let mut cursor = std::io::Cursor::new(payload.to_vec());
        let r = read_header(&mut cursor).await;
        assert!(matches!(r, Err(FramingError::NonUtf8)));
    }

    #[tokio::test]
    async fn read_header_invalid_json_is_err() {
        let payload = b"not json\n";
        let mut cursor = std::io::Cursor::new(payload.to_vec());
        let r = read_header(&mut cursor).await;
        assert!(matches!(r, Err(FramingError::InvalidJson(_))));
    }

    #[tokio::test]
    async fn read_header_rejects_overlarge() {
        // 64 KiB+1 of 'a' then a newline.
        let mut payload = vec![b'a'; 64 * 1024 + 1];
        payload.push(b'\n');
        let mut cursor = std::io::Cursor::new(payload);
        let r = read_header(&mut cursor).await;
        assert!(matches!(r, Err(FramingError::HeaderTooLarge)));
    }
}
