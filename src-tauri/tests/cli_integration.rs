// CLI socket + dispatch integration tests (EH-0006).
//
// The pure pieces (arg parsing, vault resolution, dispatch, wire-header parse)
// are unit-tested in `cli::tests` / `cli_server::tests`. These integration
// tests cover the *plumbing*: a real Unix-socket round-trip of the wire-framing
// protocol, and the dispatch→emit flow against a fake emitter capturing events.
//
// We don't spin the full `CliDaemon` here because it needs a live `AppHandle`
// (only constructable inside a Tauri runtime). Instead we exercise the same
// building blocks the daemon uses — `read_header` over a bound `UnixListener`,
// and `dispatch_request` against a captured emitter — so the daemon's behavior
// is verified without a Tauri runtime.

mod common;

use std::sync::{Arc, Mutex};

use jasper_lib::cli::{self, CliEmitter, CliRequest, DispatchOutcome};
#[cfg(unix)]
use jasper_lib::cli_server::read_header;
use jasper_lib::cli_server::WireHeader;
use jasper_lib::{GlobalConfig, VaultEntry};

// ── Wire framing over a real Unix socket ────────────────
// Windows uses named pipes for the CLI transport (see cli_server::paths),
// so these three exercise the Unix-only code path and don't apply there.

#[cfg(unix)]
#[tokio::test]
async fn read_header_over_real_unix_socket() {
    use tokio::net::UnixListener;
    // Unique temp socket path so parallel tests don't collide.
    let dir = tempfile::TempDir::new().unwrap();
    let sock_path = dir.path().join("cli.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Spawn the acceptor: read one header, echo back the parsed argv.
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let (header, _trailing) = read_header(&mut sock).await.unwrap();
        // Echo a confirmation line so the client can synchronize.
        use tokio::io::AsyncWriteExt;
        let _ = sock
            .write_all(format!("ok:{}\n", header.argv.join(",")).as_bytes())
            .await;
    });

    // Client: connect, send one framed header, read the echo.
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut sock = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
    let header = r#"{"argv":["jasper","file=Notes/Welcome.md"],"tty":false,"cwd":"/tmp"}"#;
    sock.write_all((header.to_owned() + "\n").as_bytes())
        .await
        .unwrap();
    sock.flush().await.unwrap();

    let mut buf = Vec::new();
    sock.read_to_end(&mut buf).await.unwrap();
    let reply = String::from_utf8_lossy(&buf);
    assert!(
        reply.contains("ok:jasper,file=Notes/Welcome.md"),
        "reply={reply}"
    );

    server.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn read_header_handles_trailing_bytes_after_newline() {
    // EH-0009: `read_header` hands back bytes sent past the header's newline
    // (the interactive TUI's "unshift" input) instead of silently dropping
    // them. Non-interactive callers (like the daemon's one-shot dispatch
    // path) simply don't use the returned bytes — that's how they're
    // effectively "discarded" today, not because `read_header` drops them.
    use tokio::net::UnixListener;
    let dir = tempfile::TempDir::new().unwrap();
    let sock_path = dir.path().join("cli2.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let (header, trailing) = read_header(&mut sock).await.unwrap();
        assert_eq!(header.argv, vec!["jasper".to_owned(), "search=x".into()]);
        assert_eq!(trailing, b"EXTRA_BYTES_PASSTHROUGH\n");
    });

    use tokio::io::AsyncWriteExt;
    let mut sock = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
    // Header line + trailing bytes that arrived in the same write.
    sock.write_all(b"{\"argv\":[\"jasper\",\"search=x\"]}\nEXTRA_BYTES_PASSTHROUGH\n")
        .await
        .unwrap();
    sock.flush().await.unwrap();
    // Close the write side so the server's read completes.
    drop(sock);

    server.await.unwrap();
}

// ── Handshake timeout (5s, shortened via direct timeout) ──

#[cfg(unix)]
#[tokio::test]
async fn handshake_timeout_when_no_header_sent() {
    use tokio::net::UnixListener;
    let dir = tempfile::TempDir::new().unwrap();
    let sock_path = dir.path().join("cli3.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    // Server side: wrap read_header in a SHORT timeout (mirrors the daemon's
    // HANDSHAKE_TIMEOUT but fast for tests). A client that connects and sends
    // nothing must trip the timeout, not hang.
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let r = tokio::time::timeout(
            std::time::Duration::from_millis(100),
            read_header(&mut sock),
        )
        .await;
        // The outer timeout elapses → Err (the read never completes).
        assert!(r.is_err(), "expected handshake timeout, got {:?}", r);
    });

    // Client connects and stays silent.
    let _sock = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
    // Hold the connection open (don't drop) until the server times out.
    server.await.unwrap();
}

// ── Dispatch → emit flow with a fake emitter ────────────

/// A test CliEmitter that records every (name, payload) emit call.
#[derive(Default)]
struct CapturingEmitter {
    events: Mutex<Vec<(String, String)>>,
}

impl CliEmitter for CapturingEmitter {
    fn emit(&self, name: &str, payload: &str) {
        self.events
            .lock()
            .unwrap()
            .push((name.to_owned(), payload.to_owned()));
    }
}

#[test]
fn dispatch_open_file_same_vault_emits_one_event() {
    let (_guard, root) = common::build_vault();
    let mut cfg = GlobalConfig::default();
    let id = "abc123".to_owned();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: root.to_string_lossy().into_owned(),
            ts: 0,
            open: true,
            temporary: false,
        },
    );
    let req = CliRequest::OpenFile {
        vault: Some(id.clone()),
        rel_path: "root.md".into(),
    };
    let out = cli::dispatch_request(&cfg, &req, "", Some(&id));
    let emitter = CapturingEmitter::default();
    if let DispatchOutcome::Events(events) = out {
        for (name, payload) in &events {
            cli::CliEmitter::emit(&emitter, name, payload);
        }
    }
    let captured = emitter.events.lock().unwrap();
    assert_eq!(captured.len(), 1, "no open-vault when already active");
    assert_eq!(captured[0].0, "cli://open-file");
    assert!(captured[0].1.contains("\"rel_path\":\"root.md\""));
    assert!(captured[0].1.contains("\"vault_id\":\"abc123\""));
}

#[test]
fn dispatch_open_file_different_vault_emits_open_vault_then_open_file() {
    let (_guard, root) = common::build_vault();
    let mut cfg = GlobalConfig::default();
    cfg.vaults.insert(
        "active".into(),
        VaultEntry {
            path: "/other".into(),
            ts: 0,
            open: true,
            temporary: false,
        },
    );
    cfg.vaults.insert(
        "target".into(),
        VaultEntry {
            path: root.to_string_lossy().into_owned(),
            ts: 0,
            open: false,
            temporary: false,
        },
    );
    let req = CliRequest::OpenFile {
        vault: Some("target".into()),
        rel_path: "root.md".into(),
    };
    let out = cli::dispatch_request(&cfg, &req, "", Some("active"));
    let emitter = Arc::new(CapturingEmitter::default());
    if let DispatchOutcome::Events(events) = out {
        for (name, payload) in &events {
            cli::CliEmitter::emit(emitter.as_ref(), name, payload);
        }
    }
    let captured = emitter.events.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].0, "cli://open-vault");
    assert!(captured[0].1.contains("\"target\""));
    assert_eq!(captured[1].0, "cli://open-file");
}

#[test]
fn dispatch_search_emits_search_event() {
    let (_guard, root) = common::build_vault();
    let mut cfg = GlobalConfig::default();
    let id = "v1".to_owned();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: root.to_string_lossy().into_owned(),
            ts: 0,
            open: true,
            temporary: false,
        },
    );
    let req = CliRequest::Search {
        vault: Some(id.clone()),
        query: "hello world".into(),
    };
    let out = cli::dispatch_request(&cfg, &req, "", Some(&id));
    let emitter = CapturingEmitter::default();
    if let DispatchOutcome::Events(events) = out {
        for (name, payload) in &events {
            cli::CliEmitter::emit(&emitter, name, payload);
        }
    }
    let captured = emitter.events.lock().unwrap();
    assert_eq!(captured.len(), 1);
    assert_eq!(captured[0].0, "cli://search");
    assert!(captured[0].1.contains("\"query\":\"hello world\""));
}

#[test]
fn dispatch_cwd_ancestor_resolves_when_no_explicit_vault() {
    // Running `jasper search=x` from inside a vault dir should target that vault
    // even without `vault=`. Here the vault is already the active one, so only
    // the search event fires (no open-vault).
    let (_guard, root) = common::build_vault();
    let mut cfg = GlobalConfig::default();
    let id = "v1".to_owned();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: root.to_string_lossy().into_owned(),
            ts: 0,
            open: true,
            temporary: false,
        },
    );
    let cwd = root.to_string_lossy().into_owned();
    let req = CliRequest::Search {
        vault: None,
        query: "x".into(),
    };
    let out = cli::dispatch_request(&cfg, &req, &cwd, Some(&id));
    let emitter = CapturingEmitter::default();
    if let DispatchOutcome::Events(events) = out {
        for (name, payload) in &events {
            cli::CliEmitter::emit(&emitter, name, payload);
        }
    }
    let captured = emitter.events.lock().unwrap();
    assert_eq!(
        captured.len(),
        1,
        "no open-vault when target is already active"
    );
    assert_eq!(captured[0].0, "cli://search");
    assert!(captured[0].1.contains("\"vault_id\":\"v1\""));
}

#[test]
fn dispatch_cwd_ancestor_when_no_active_vault_emits_open_vault_first() {
    // Same as above but the app has NO active vault yet — the resolved vault
    // must be opened before the search runs.
    let (_guard, root) = common::build_vault();
    let mut cfg = GlobalConfig::default();
    let id = "v1".to_owned();
    cfg.vaults.insert(
        id.clone(),
        VaultEntry {
            path: root.to_string_lossy().into_owned(),
            ts: 0,
            open: false,
            temporary: false,
        },
    );
    let cwd = root.to_string_lossy().into_owned();
    let req = CliRequest::Search {
        vault: None,
        query: "x".into(),
    };
    let out = cli::dispatch_request(&cfg, &req, &cwd, None);
    let emitter = CapturingEmitter::default();
    if let DispatchOutcome::Events(events) = out {
        for (name, payload) in &events {
            cli::CliEmitter::emit(&emitter, name, payload);
        }
    }
    let captured = emitter.events.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(captured[0].0, "cli://open-vault");
    assert_eq!(captured[1].0, "cli://search");
}

#[test]
fn wire_header_serde_round_trips_full_shape() {
    let h = WireHeader {
        argv: vec!["jasper".into(), "vault=my".into(), "file=a b.md".into()],
        tty: true,
        cwd: "/home/me".into(),
    };
    let s = serde_json::to_string(&h).unwrap();
    // The daemon reads one line; simulate that by adding + stripping \n.
    let line = s + "\n";
    let parsed: WireHeader = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(parsed.argv, h.argv);
    assert!(parsed.tty);
    assert_eq!(parsed.cwd, "/home/me");
}
