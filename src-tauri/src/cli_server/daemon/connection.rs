use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Manager, Runtime};

use super::interactive::run_interactive_session;
use super::{AppEmitter, HANDSHAKE_TIMEOUT};
use crate::cli::{self, parse_cli_args, CliEmitter, CliRequest, DispatchOutcome};
use crate::cli_server::completions::CandidateSources;
use crate::cli_server::framing::{framing_err_msg, read_header, FramingError};
use crate::cli_server::paths::socket_path;
use crate::config::GlobalConfig;
use crate::AppState;

/// The daemon's async entry: bind the listener and accept connections until the
/// shutdown signal fires.
#[cfg(unix)]
pub async fn daemon_main<R: Runtime>(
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
pub async fn daemon_main<R: Runtime>(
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
        // Remote (SMB) clients are refused; tokio's default, stated so it
        // never silently changes. Local access is the pipe's default DACL,
        // an accepted risk (docs/SECURITY.md §9).
        let server = match ServerOptions::new()
            .first_pipe_instance(first_instance)
            .reject_remote_clients(true)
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
pub async fn handle_connection<S, R>(mut stream: S, app: AppHandle<R>, emitter: Arc<AppEmitter<R>>)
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
        // "The active vault" is the primary (focused, else main) window's.
        // `None` just means no vault is open there, which `dispatch_request`
        // handles.
        let active_id = crate::commands::external_open::primary_vault_id(&app);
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
pub fn outcome_to_reply<R: Runtime>(
    app: &AppHandle<R>,
    emitter: &AppEmitter<R>,
    outcome: DispatchOutcome,
) -> String {
    match outcome {
        DispatchOutcome::Events(events) => {
            for (name, payload) in &events {
                CliEmitter::emit(emitter, name, payload);
            }
            // Best-effort: focus the window the events went to.
            #[cfg(desktop)]
            {
                let target = match events.first() {
                    Some((n, p)) => crate::commands::external_open::target_for_event(app, n, p),
                    None => crate::commands::external_open::primary_window_label(app),
                };
                if let Some(win) = app.get_webview_window(&target) {
                    let _ = win.unminimize();
                    let _ = win.set_focus();
                }
            }
            format!("ok: {} event(s) dispatched", events.len())
        }
        DispatchOutcome::Message(m) => m,
        // Vault verbs block on the mutation worker; the daemon runtime is
        // multi-threaded, so hand this worker thread off while we wait.
        DispatchOutcome::Op(op) => {
            tokio::task::block_in_place(|| crate::cli_server::ops_exec::run_op(app, op))
        }
    }
}

/// Collects the current Tab-completion candidate sources (EH-0010): the
/// static command-id registry (`crate::hotkeys::default_hotkeys`), the
/// active vault's file list (uncapped here — `completions::compile` applies
/// the `MAX_FILE_CANDIDATES` cap), and `cfg`'s registered vault ids. No new
/// dispatch plumbing: every source already exists for other purposes. Cheap
/// enough to call on every Tab press (one interactive human typing, not a
/// hot loop) and keeps the file list in sync with concurrent edits.
pub fn collect_candidate_sources<R: Runtime>(
    app: &AppHandle<R>,
    cfg: &GlobalConfig,
) -> CandidateSources {
    let commands = crate::hotkeys::default_hotkeys().into_keys().collect();
    let vaults = cfg.vaults.keys().cloned().collect();
    let label = crate::commands::external_open::primary_window_label(app);
    let files = app
        .try_state::<AppState>()
        .and_then(|s| s.existing_session(&label))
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
