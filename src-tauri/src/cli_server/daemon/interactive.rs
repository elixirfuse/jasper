use tauri::{AppHandle, Runtime};

use super::connection::{collect_candidate_sources, live_config, outcome_to_reply, CLI_OFF};
use crate::cli;
use crate::cli_server::tui::{self, SessionEvent, TuiSession};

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
///
/// The settings are read again for every line and every Tab: a session can stay
/// open for days, and ends once the command line interface is turned off.
pub async fn run_interactive_session<S, R>(
    mut stream: S,
    app: AppHandle<R>,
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
    // The start of a character whose other bytes come with the next read. Not
    // in `pending`: that is taken without reading, which would spin.
    let mut carry: Vec<u8> = Vec::new();
    loop {
        let chunk: Vec<u8> = if !pending.is_empty() {
            tui::whole_chars(&mut carry, &std::mem::take(&mut pending))
        } else {
            match stream.read(&mut read_buf).await {
                Ok(0) => return, // client disconnected
                Ok(n) => tui::whole_chars(&mut carry, &read_buf[..n]),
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
                tui::Key::Tab | tui::Key::BackTab if !session.is_searching() => {
                    let Some(cfg) = live_config(&app) else {
                        let bye = format!("\r\n{CLI_OFF}\r\n");
                        let _ = stream.write_all(bye.as_bytes()).await;
                        return;
                    };
                    let sources = collect_candidate_sources(&app, &cfg);
                    session.cycle_completion(&sources, key == tui::Key::Tab)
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
                        let Some(cfg) = live_config(&app) else {
                            let bye = format!("{CLI_OFF}\r\n");
                            let _ = stream.write_all(bye.as_bytes()).await;
                            return;
                        };
                        let active_id = crate::commands::external_open::primary_vault_id(&app);
                        let mut argv = vec!["jasper".to_owned()];
                        argv.extend(cli::split_line(&line));
                        let request = cli::parse_cli_args(&argv, false);
                        let outcome =
                            cli::dispatch_request(&cfg, &request, &cwd, active_id.as_deref());
                        let reply = outcome_to_reply(&app, outcome);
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
