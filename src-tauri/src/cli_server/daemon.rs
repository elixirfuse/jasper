use super::completions::CandidateSources;
use super::framing::{framing_err_msg, read_header, FramingError};
use super::paths::socket_path;
use super::tui::{self, SessionEvent, TuiSession};
use crate::cli::{self, parse_cli_args, CliEmitter, CliRequest, DispatchOutcome};
use crate::config::GlobalConfig;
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
        // NOTE: we deliberately do NOT chmod the parent dir. The socket path is
        // $HOME/.jasper-cli.sock (macOS) or $XDG_RUNTIME_DIR/.jasper-cli.sock
        // (Linux) — parent is the user's home / runtime dir, which we don't own
        // the permission policy for (forcing $HOME to 0700 would be overreach).
        // The 0600 socket-file mode below is the actual control: connecting to a
        // Unix socket requires write permission on the socket file, so 0600
        // restricts connect() to the owner regardless of parent dir mode.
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
    let (header, trailing) =
        match tokio::time::timeout(HANDSHAKE_TIMEOUT, read_header(&mut stream)).await {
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

    let request = parse_cli_args(&header.argv, header.tty);

    // Interactive is I/O-bound (it owns the socket for the life of the
    // session, decoding keystrokes) so it can't be expressed as a
    // `DispatchOutcome` — hand it off to the TUI loop instead of the
    // one-shot dispatch below.
    if matches!(request, CliRequest::Interactive) {
        // Scoped so the `State` borrow of `app` ends before `app` moves into
        // `run_interactive_session` below.
        let maybe_cfg = match app.try_state::<AppState>() {
            Some(state) => state.config.lock().ok().map(|g| g.clone()),
            None => {
                let _ = stream.write_all(b"error: app state unavailable\n").await;
                return;
            }
        };
        let Some(cfg) = maybe_cfg else {
            let _ = stream.write_all(b"error: config unavailable\n").await;
            return;
        };
        run_interactive_session(stream, app, emitter, cfg, header.cwd, trailing).await;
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
        cli::dispatch_request(&cfg, &request, &header.cwd, active_id.as_deref())
    };

    let reply = format!("{}\n", outcome_to_reply(&app, emitter.as_ref(), outcome));
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.flush().await;
}

/// Turn a [`DispatchOutcome`] into the human-readable reply line, emitting
/// events and best-effort-focusing the main window as a side effect of
/// `Events`. Shared by the one-shot dispatch path above and the interactive
/// TUI loop's per-submitted-line dispatch below, so the two can't drift.
fn outcome_to_reply<R: Runtime>(
    app: &AppHandle<R>,
    emitter: &AppEmitter<R>,
    outcome: DispatchOutcome,
) -> String {
    match outcome {
        DispatchOutcome::Events(events) => {
            for (name, payload) in &events {
                CliEmitter::emit(emitter, name, payload);
            }
            // Best-effort: focus the main window so the user sees the result.
            #[cfg(desktop)]
            {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                }
            }
            format!("ok: {} event(s) dispatched", events.len())
        }
        DispatchOutcome::Message(m) => m,
    }
}

/// Collects the current Tab-completion candidate sources (EH-0010): the
/// static command-id registry (`crate::hotkeys::default_hotkeys`), the
/// active vault's file list (uncapped here — `completions::compile` applies
/// the `MAX_FILE_CANDIDATES` cap), and `cfg`'s registered vault ids. No new
/// dispatch plumbing: every source already exists for other purposes. Cheap
/// enough to call on every Tab press (one interactive human typing, not a
/// hot loop) and keeps the file list in sync with concurrent edits.
fn collect_candidate_sources<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &GlobalConfig,
) -> CandidateSources {
    let commands = crate::hotkeys::default_hotkeys().into_keys().collect();
    let vaults = cfg.vaults.keys().cloned().collect();
    let files = app
        .try_state::<AppState>()
        .and_then(|s| s.vault_root())
        .and_then(|root| crate::fsio::read_tree(&root).ok())
        .map(|nodes| {
            nodes
                .into_iter()
                .filter(|n| n.kind == "file")
                .map(|n| n.rel_path)
                .collect()
        })
        .unwrap_or_default();
    CandidateSources {
        commands,
        files,
        vaults,
    }
}

/// The interactive TUI loop for a `CliRequest::Interactive` connection
/// (EH-0009). Owns `stream` for the rest of the session: renders a prompt,
/// decodes incoming bytes into [`tui::Key`]s via [`tui::decode_keys`], applies
/// them to a [`TuiSession`], and dispatches each submitted line through the
/// same [`cli::dispatch_request`] funnel the one-shot path uses. Exits on
/// Ctrl+D (empty line) or when the client disconnects.
///
/// `leftover` is bytes `read_header` already pulled off the wire past the
/// header's newline (the client's first keystrokes, if sent in the same
/// write as the header) — processed before any further socket reads so
/// nothing typed before the prompt renders is lost.
async fn run_interactive_session<S, R>(
    mut stream: S,
    app: AppHandle<R>,
    emitter: Arc<AppEmitter<R>>,
    cfg: GlobalConfig,
    cwd: String,
    leftover: Vec<u8>,
) where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    R: Runtime,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PROMPT: &str = "jasper> ";
    let mut session = TuiSession::new();

    if stream
        .write_all(render_current_line(&session, PROMPT).as_bytes())
        .await
        .is_err()
    {
        return;
    }
    if stream.flush().await.is_err() {
        return;
    }

    let mut pending = leftover;
    let mut read_buf = [0u8; 1024];
    loop {
        let chunk: Vec<u8> = if !pending.is_empty() {
            std::mem::take(&mut pending)
        } else {
            match stream.read(&mut read_buf).await {
                Ok(0) => return, // client disconnected
                Ok(n) => read_buf[..n].to_vec(),
                Err(_) => return,
            }
        };

        for key in tui::decode_keys(&chunk) {
            // Tab/Shift+Tab need the candidate sources, which `apply` (a
            // pure key-effect function) doesn't have — cycle_completion is
            // the daemon's one piece of Tab-specific wiring; every other
            // key still flows through the ordinary `apply` path. Completion
            // has no meaning during reverse history search (EH-0011 §4), so
            // let `apply` handle Tab/BackTab there too — it treats them like
            // any other "exit search" key.
            let event = match key {
                tui::Key::Tab if !session.is_searching() => {
                    session.cycle_completion(&collect_candidate_sources(&app, &cfg), true)
                }
                tui::Key::BackTab if !session.is_searching() => {
                    session.cycle_completion(&collect_candidate_sources(&app, &cfg), false)
                }
                _ => session.apply(key),
            };
            match event {
                SessionEvent::Ignored => {}
                SessionEvent::Redraw => {
                    if stream
                        .write_all(render_current_line(&session, PROMPT).as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
                SessionEvent::Interrupt => {
                    // Readline behavior: abandon the current (already-cleared)
                    // line and start fresh on a new row.
                    if stream.write_all(b"\r\n").await.is_err()
                        || stream
                            .write_all(render_current_line(&session, PROMPT).as_bytes())
                            .await
                            .is_err()
                    {
                        return;
                    }
                }
                SessionEvent::Exit => {
                    let _ = stream.write_all(b"\r\n").await;
                    let _ = stream.flush().await;
                    return;
                }
                SessionEvent::Submit(line) => {
                    if stream.write_all(b"\r\n").await.is_err() {
                        return;
                    }
                    if !line.trim().is_empty() {
                        let active_id = app
                            .try_state::<AppState>()
                            .and_then(|s| s.active_vault_id());
                        let mut argv = vec!["jasper".to_owned()];
                        argv.extend(cli::split_line(&line));
                        let request = parse_cli_args(&argv, false);
                        let outcome =
                            cli::dispatch_request(&cfg, &request, &cwd, active_id.as_deref());
                        let reply = outcome_to_reply(&app, emitter.as_ref(), outcome);
                        for l in reply.lines() {
                            if stream.write_all(l.as_bytes()).await.is_err()
                                || stream.write_all(b"\r\n").await.is_err()
                            {
                                return;
                            }
                        }
                    }
                    if stream
                        .write_all(render_current_line(&session, PROMPT).as_bytes())
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }
        if stream.flush().await.is_err() {
            return;
        }
    }
}

/// Render whatever the session should currently show: the reverse-history-
/// search line (Ctrl+R, EH-0011 §4) while search mode is active, or the
/// ordinary prompt/buffer line otherwise.
fn render_current_line(session: &TuiSession, prompt: &str) -> String {
    match session.search_state() {
        Some((query, matched)) => tui::ansi::render_search_line(query, matched.as_ref()),
        None => tui::ansi::render_line(prompt, session.buffer()),
    }
}
