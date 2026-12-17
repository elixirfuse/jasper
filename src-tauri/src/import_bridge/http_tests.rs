//! `UreqTransport` against a loopback server. The server speaks plain http,
//! so these drive `send` on an agent built by the same `agent()` with only
//! `https_only` off; `the_real_agent_is_https_only` covers that flag.

use super::*;
use crate::http_test_server::{endless, redirect, response, TestServer};

fn loopback(max_bytes: u64) -> UreqTransport {
    UreqTransport {
        agent: agent(false),
        max_bytes,
    }
}

#[test]
fn the_real_agent_carries_the_promised_limits() {
    let t = UreqTransport::default();
    assert_eq!(t.max_bytes, 200 * 1024 * 1024);
    let config = t.agent.config();
    assert!(config.https_only());
    assert_eq!(config.max_redirects(), 5);
    assert_eq!(config.redirect_auth_headers(), RedirectAuthHeaders::Never);
    assert!(config.proxy().is_none());
    assert_eq!(config.timeouts().connect, Some(Duration::from_secs(10)));
    assert_eq!(config.timeout_per_read(), Some(Duration::from_secs(60)));
}

#[test]
fn the_real_agent_is_https_only() {
    // Past `check_url`, ureq itself refuses plain http (it applies the same
    // rule to every redirect hop), and the server never sees a request.
    let server = TestServer::start(|_| response(200, &[], b"no"));
    let t = UreqTransport::default();
    assert!(t
        .send(HttpRequest::get(format!("{}/x", server.base)))
        .is_err());
    assert!(server.heads().is_empty());
}

#[test]
fn the_bearer_token_is_not_forwarded_on_a_redirect() {
    let server = TestServer::start(|path| match path {
        "/start" => redirect("/next"),
        _ => response(200, &[], b"ok"),
    });
    let req = HttpRequest::get(format!("{}/start", server.base)).with_bearer("secret-token");
    let resp = loopback(1024).send(req).unwrap();
    assert_eq!((resp.status, resp.body.as_slice()), (200, &b"ok"[..]));
    let heads = server.heads();
    assert_eq!(heads.len(), 2);
    assert!(heads[0].contains("authorization: bearer secret-token"));
    // Same host, and still stripped.
    assert!(heads[1].starts_with("get /next "));
    assert!(!heads[1].contains("authorization"));
}

#[test]
fn five_redirects_are_followed_and_a_sixth_is_refused() {
    let hops = || {
        TestServer::start(|path| match path.strip_prefix("/hop/") {
            Some("0") => response(200, &[], b"done"),
            Some(n) => redirect(&format!("/hop/{}", n.parse::<u32>().unwrap() - 1)),
            None => response(404, &[], b""),
        })
    };
    let server = hops();
    let ok = loopback(1024)
        .send(HttpRequest::get(format!("{}/hop/5", server.base)))
        .unwrap();
    assert_eq!(ok.body, b"done");
    let server = hops();
    assert!(loopback(1024)
        .send(HttpRequest::get(format!("{}/hop/6", server.base)))
        .is_err());
    assert_eq!(server.heads().len(), 6);
}

#[test]
fn the_body_cap_stops_reading_at_the_limit() {
    let server = TestServer::start(|path| match path {
        "/exact" => response(200, &[], b"abcd"),
        "/over" => response(200, &[], b"abcde"),
        _ => endless(),
    });
    let t = loopback(4);
    let get = |p: &str| t.send(HttpRequest::get(format!("{}{p}", server.base)));
    assert_eq!(get("/exact").unwrap().body, b"abcd");
    assert!(get("/over").is_err());
    // A body that never ends returns an error instead of filling memory.
    assert!(get("/endless").is_err());
}

#[test]
fn an_error_status_is_a_response_with_its_headers() {
    let server = TestServer::start(|_| response(429, &[("Retry-After", "3")], b"slow"));
    let resp = loopback(1024)
        .send(HttpRequest::get(format!("{}/x", server.base)))
        .unwrap();
    assert_eq!(resp.status, 429);
    assert_eq!(resp.header("retry-after"), Some("3"));
    assert_eq!(resp.body, b"slow");
}
