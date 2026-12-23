use std::time::Duration;
use tauri::{AppHandle, Runtime};

use crate::cli::CliEmitter;

/// Socket connection handling, listener loop, and message parsing for CLI clients.
pub mod connection;
/// Interactive terminal session loop (REPL) processing inputs and rendering outputs.
pub mod interactive;

/// Handshake timeout: a connection that doesn't send the JSON header within this
/// window is dropped (prevents stale/abandoned connections from locking a slot).
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The one window a request's events go to: a `cli://open-vault` decides (so
/// the `open-file` that follows it lands in the same window), else the first
/// event. `resolve` maps an event to a window label.
pub(crate) fn batch_target(
    events: &[(&'static str, String)],
    resolve: impl Fn(&str, &str) -> String,
) -> String {
    let (name, payload) = events
        .iter()
        .find(|(name, _)| *name == "cli://open-vault")
        .or(events.first())
        .map_or(("", ""), |(name, payload)| (*name, payload.as_str()));
    resolve(name, payload)
}

/// Emits the events of ONE request to the window that request is for. Made per
/// request: which window that is changes with every open, close and focus.
pub struct AppEmitter<R: Runtime> {
    app: AppHandle<R>,
    pub(crate) target: String,
}

impl<R: Runtime> AppEmitter<R> {
    /// An emitter for `events`, with the window for them chosen now.
    pub fn for_batch(app: AppHandle<R>, events: &[(&'static str, String)]) -> Self {
        let target = batch_target(events, |name, payload| {
            crate::commands::external_open::target_for_event(&app, name, payload)
        });
        Self { app, target }
    }
}

impl<R: Runtime> CliEmitter for AppEmitter<R> {
    fn emit(&self, name: &str, payload: &str) {
        // The dispatch payloads are JSON strings; re-parse to emit as a real
        // JSON value so the frontend gets an object, not a string-of-JSON.
        let value: serde_json::Value =
            serde_json::from_str(payload).unwrap_or(serde_json::Value::String(payload.to_owned()));
        // One window acts on a CLI event, not all of them (per-window vaults).
        if let Err(e) = crate::session::emit_to_session(&self.app, &self.target, name, value) {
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
                runtime.block_on(connection::daemon_main(app, shutdown_rx));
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
