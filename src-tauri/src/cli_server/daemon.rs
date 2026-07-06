use super::framing::{framing_err_msg, read_header, FramingError};
use super::paths::socket_path;
use crate::cli::{self, parse_cli_args, CliEmitter, DispatchOutcome};
use crate::AppState;
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, Runtime};

/// Handshake timeout: a connection that doesn't send the JSON header within this
/// window is dropped (prevents stale/abandoned connections from locking a slot).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// Emit events to the frontend via a real `AppHandle`. The daemon holds an
/// `Arc<AppEmitter<R>>` so the tokio task can emit without borrowing the handle.
pub struct AppEmitter<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> AppEmitter<R> {
    /// Creates a new `AppEmitter` wrapping the given Tauri `AppHandle`.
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
    // #40: Check liveness before unlinking — try connecting first. Only unlink
    // if the connect fails (ECONNREFUSED = truly stale). A connect that succeeds
    // means another instance is still serving, and we should not steal its socket.
    if path.exists() {
        match tokio::net::UnixStream::connect(&path).await {
            Ok(_) => {
                eprintln!(
                    "[cli] socket {:?} is live — another instance may be running. Refusing to bind.",
                    path
                );
                return;
            }
            Err(_) => {
                // Connection failed: socket is stale — safe to unlink.
                let _ = std::fs::remove_file(&path);
            }
        }
    }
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
    // #10: Restrict the socket to the owner (0600). Created with the process
    // umask by default, so on a shared/multi-user host another local user could
    // otherwise connect and drive the app. chmod immediately after bind.
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)) {
            eprintln!("[cli] chmod socket {:?} to 0600 failed: {e:?}", path);
        }
    }
    eprintln!("[cli] daemon listening on {:?}", path);

    // Cap concurrent connections: a misbehaving local process shouldn't be
    // able to exhaust the app's tokio task budget by flooding the socket.
    let semaphore = Arc::new(tokio::sync::Semaphore::new(16));

    tokio::select! {
        // Accept loop: each connection acquires a semaphore permit before
        // spawning; when all permits are held, new connections queue in the
        // OS TCP backlog until one completes.
        _ = async {
            loop {
                match listener.accept().await {
                    Ok((stream, _peer)) => {
                        let permit = semaphore.clone().acquire_owned().await;
                        let app = app.clone();
                        let emitter = Arc::clone(&emitter);
                        tokio::spawn(async move {
                            let _permit = permit; // hold until handler returns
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
    let semaphore = Arc::new(tokio::sync::Semaphore::new(16));
    // #10: The FIRST server instance must claim the pipe name exclusively
    // (`first_pipe_instance(true)`); a create failure then means another
    // process already owns the name — refuse to run rather than squat behind
    // it. Subsequent instances (one per accepted connection) use `false`.
    let mut first_instance = true;
    loop {
        let server = match ServerOptions::new()
            .first_pipe_instance(first_instance)
            .create(&pipe_name)
        {
            Ok(s) => s,
            Err(e) => {
                if first_instance {
                    eprintln!(
                        "[cli] pipe {pipe_name} already owned (another instance running?): {e:?}"
                    );
                    return;
                }
                eprintln!("[cli] pipe create failed: {e:?}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        first_instance = false;
        // Race connect against shutdown.
        tokio::select! {
            res = server.connect() => {
                if let Err(e) = res {
                    eprintln!("[cli] pipe connect failed: {e:?}");
                    continue;
                }
                let permit = semaphore.clone().acquire_owned().await;
                let app = app.clone();
                let emitter = Arc::clone(&emitter);
                tokio::spawn(async move {
                    let _permit = permit;
                    handle_connection(server, app, emitter).await;
                });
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
    let cli_enabled = match app.try_state::<AppState>() {
        Some(s) => match s.config.lock() {
            Ok(g) => g.cli,
            Err(_) => false,
        },
        None => false,
    };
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
        // #44: Handle poisoned mutexes (std Mutex on tokio runtime — a panicked
        // main-thread handler could poison these). Return an error to the caller
        // rather than panicking the connection handler. Guards are dropped before
        // any await so the future stays Send.
        let maybe_cfg = state.config.lock().ok().map(|g| g.clone());
        if maybe_cfg.is_none() {
            let _ = stream.write_all(b"error: config unavailable\n").await;
            return;
        }
        let cfg = maybe_cfg.unwrap();
        // `active_vault_id()` is poison-tolerant (recovers the inner value), so
        // there's no separate "state unavailable" branch — `None` just means no
        // vault is open, which `dispatch_request` handles.
        let active_id = state.active_vault_id();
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
