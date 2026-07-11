use std::sync::Arc;
use tauri::{AppHandle, Manager, Runtime};

use super::connection::{collect_candidate_sources, outcome_to_reply};
use super::AppEmitter;
use crate::cli;
use crate::cli_server::tui::{self, SessionEvent, TuiSession};
use crate::config::GlobalConfig;
use crate::AppState;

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
pub async fn run_interactive_session<S, R>(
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
                        let request = cli::parse_cli_args(&argv, false);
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
