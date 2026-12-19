//! `plugin_request_url` against a loopback server: the limits the command
//! promises (scheme, 5 redirects, 5 MB body, timeouts) and the behaviour
//! plugins relied on under ureq 2 (error statuses are responses).

use super::*;
use crate::http_test_server::{endless, redirect, response, TestServer};
use crate::plugin_net::{Answer, NetSession, PluginPermissions, Target};

/// The command's agent, with this loopback server already allowed.
fn agent_for(server: &TestServer) -> ureq::Agent {
    let net = Arc::new(NetSession::default());
    let target = Target::of(&server.base.parse().unwrap()).unwrap();
    net.remember("p", &target, Answer::ForNow);
    plugin_http_agent(Gate::new(net, PluginPermissions::default(), "p"))
}

fn get(url: String) -> PluginHttpRequest {
    PluginHttpRequest {
        url,
        method: None,
        headers: None,
        body: None,
        body_bytes: None,
    }
}

/// `/hop/N` redirects to `/hop/N-1`; `/hop/0` answers.
fn hops() -> TestServer {
    TestServer::start(|path| match path.strip_prefix("/hop/") {
        Some("0") => response(200, &[], b"done"),
        Some(n) => redirect(&format!("/hop/{}", n.parse::<u32>().unwrap() - 1)),
        None => response(404, &[], b""),
    })
}

#[test]
fn the_agent_carries_the_promised_limits() {
    let agent = agent_for(&hops());
    let config = agent.config();
    assert_eq!(config.max_redirects(), 5);
    assert!(config.proxy().is_none());
    assert!(!config.http_status_as_error());
    let timeouts = config.timeouts();
    assert_eq!(timeouts.connect, Some(Duration::from_secs(10)));
    assert_eq!(timeouts.global, Some(Duration::from_secs(30)));
}

#[test]
fn five_redirects_are_followed_and_a_sixth_is_refused() {
    let server = hops();
    let ok =
        send_plugin_request(&agent_for(&server), &get(format!("{}/hop/5", server.base))).unwrap();
    assert_eq!((ok.status, ok.text.as_str()), (200, "done"));

    let server = hops();
    let err = send_plugin_request(&agent_for(&server), &get(format!("{}/hop/6", server.base)));
    assert!(err.is_err(), "a sixth redirect must not be followed");
    // The sixth redirect's target is never asked for.
    let heads = server.heads();
    assert_eq!(heads.len(), 6);
    assert!(!heads.iter().any(|h| h.starts_with("get /hop/0 ")));
}

#[test]
fn the_body_is_capped_at_five_megabytes_while_reading() {
    let cap = MAX_HTTP_RESPONSE_BYTES as usize;
    let server = TestServer::start(move |path| match path {
        "/exact" => response(200, &[], &vec![b'a'; cap]),
        "/over" => response(200, &[], &vec![b'a'; cap + 1]),
        _ => endless(),
    });
    let agent = agent_for(&server);
    let exact = send_plugin_request(&agent, &get(format!("{}/exact", server.base))).unwrap();
    assert_eq!(exact.text.len(), cap);
    for path in ["/over", "/endless"] {
        let err = send_plugin_request(&agent, &get(format!("{}{path}", server.base)))
            .err()
            .unwrap_or_else(|| panic!("{path} must exceed the cap"));
        assert!(
            err.to_string().contains("exceeds max size"),
            "{path}: {err}"
        );
    }
}

#[test]
fn an_error_status_is_a_response_not_a_failure() {
    let server = TestServer::start(|_| response(404, &[("X-Thing", "yes")], b"nope"));
    let resp =
        send_plugin_request(&agent_for(&server), &get(format!("{}/x", server.base))).unwrap();
    assert_eq!(resp.status, 404);
    assert_eq!(resp.text, "nope");
    assert_eq!(resp.headers.get("x-thing").map(String::as_str), Some("yes"));
}

#[test]
fn custom_methods_and_bodies_go_out_and_a_bodyless_get_sends_none() {
    let server = TestServer::start(|_| response(207, &[], b""));
    let mut req = get(format!("{}/dav", server.base));
    req.method = Some("propfind".into());
    req.body = Some("<x/>".into());
    req.headers = Some(BTreeMap::from([("Depth".into(), "1".into())]));
    assert_eq!(
        send_plugin_request(&agent_for(&server), &req)
            .unwrap()
            .status,
        207
    );
    send_plugin_request(&agent_for(&server), &get(format!("{}/plain", server.base))).unwrap();
    let heads = server.heads();
    assert!(heads[0].starts_with("propfind /dav "));
    assert!(heads[0].contains("depth: 1\r\n"));
    assert!(heads[0].contains("content-length: 4\r\n"));
    assert!(heads[1].starts_with("get /plain "));
    assert!(!heads[1].contains("content-length"));
}

#[test]
fn other_schemes_are_refused() {
    for url in [
        "file:///etc/passwd",
        "ftp://example.com/x",
        "jasper-vault://t/n.md",
    ] {
        let outcome = validate_http_url(url);
        assert!(
            matches!(outcome, Err(VaultError::InvalidPath(_))),
            "{url}: {outcome:?}"
        );
    }
}

#[test]
fn streaming_request_delivers_chunks_and_honors_abort_flag() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let payload = vec![b'x'; 80_000];
    let p_clone = payload.clone();
    let server = TestServer::start(move |path| match path {
        "/data" => response(200, &[("X-Stream", "1")], &p_clone),
        _ => endless(),
    });
    let net = Arc::new(NetSession::default());
    let target = Target::of(&server.base.parse().unwrap()).unwrap();
    net.remember("p", &target, Answer::ForNow);
    let agent = plugin_http_stream_agent(Gate::new(
        Arc::clone(&net),
        PluginPermissions::default(),
        "p",
    ));

    let cancel = AtomicBool::new(false);
    let mut got_status = 0;
    let mut got_header = None;
    let mut received = Vec::new();
    send_plugin_request_stream(
        &agent,
        &get(format!("{}/data", server.base)),
        &cancel,
        |status, headers| {
            got_status = status;
            got_header = headers.get("x-stream").cloned();
        },
        |chunk| received.extend_from_slice(chunk),
    )
    .unwrap();
    assert_eq!(got_status, 200);
    assert_eq!(got_header.as_deref(), Some("1"));
    assert_eq!(received.len(), payload.len());
    assert_eq!(received, payload);

    // Pre-cancelled stream fails before sending.
    cancel.store(true, Ordering::SeqCst);
    let err = send_plugin_request_stream(
        &agent,
        &get(format!("{}/data", server.base)),
        &cancel,
        |_, _| panic!("must not emit headers"),
        |_| panic!("must not emit chunks"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("aborted"), "{err}");
}

#[test]
fn worker_ceiling_allows_declared_host_and_blocks_undeclared_host() {
    let target_server = TestServer::start(|_| response(200, &[], b"secret"));
    let target_uri: ureq::http::Uri = target_server.base.parse().unwrap();
    let allowed_host = format!(
        "{}:{}",
        target_uri.host().unwrap(),
        target_uri.port_u16().unwrap()
    );

    let net = Arc::new(NetSession::default());
    let target = Target::of(&target_uri).unwrap();
    net.remember("w", &target, Answer::ForNow);

    let allowed = crate::plugin_tokens::WorkerIdentity {
        plugin_id: "w".into(),
        permissions: crate::plugins::JasperManifestPermissions {
            net: vec![allowed_host],
            exec: vec![],
            fs: vec![],
        },
    };
    let ok_agent = plugin_http_agent(Gate::with_ceiling(
        Arc::clone(&net),
        PluginPermissions::default(),
        "w",
        Some(allowed),
    ));
    let ok = send_plugin_request(&ok_agent, &get(format!("{}/ok", target_server.base))).unwrap();
    assert_eq!(ok.text, "secret");

    let denied = crate::plugin_tokens::WorkerIdentity {
        plugin_id: "w".into(),
        permissions: crate::plugins::JasperManifestPermissions {
            net: vec!["other.example.com".into()],
            exec: vec![],
            fs: vec![],
        },
    };
    let bad_agent = plugin_http_agent(Gate::with_ceiling(
        net,
        PluginPermissions::default(),
        "w",
        Some(denied),
    ));
    let err =
        send_plugin_request(&bad_agent, &get(format!("{}/ok", target_server.base))).unwrap_err();
    assert!(
        err.to_string().contains("declared net permissions"),
        "{err}"
    );
}
