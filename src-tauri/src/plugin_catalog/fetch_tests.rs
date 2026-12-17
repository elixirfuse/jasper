//! `fetch_via` against a loopback server, with the allowlist swapped for
//! one that admits that server's paths. `fetch` itself always uses
//! `check_url` (tested in `url_allowlist`).

use super::*;
use crate::http_test_server::{endless, redirect, response, TestServer};

fn serve() -> TestServer {
    TestServer::start(|path| match path {
        "/ok" => response(200, &[], b"body"),
        "/big" => response(200, &[], b"12345"),
        "/endless" => endless(),
        "/missing" => response(404, &[], b""),
        "/broken" => response(500, &[], b""),
        "/to-ok" => redirect("/ok"),
        "/to-elsewhere" => redirect("/forbidden"),
        "/loop" => redirect("/loop"),
        _ => response(200, &[], b"should not be reached"),
    })
}

/// Admits the server's own URLs except `/forbidden`.
fn allow(base: &str) -> impl Fn(&str) -> Result<(), FetchError> + '_ {
    move |url: &str| {
        if url.starts_with(base) && !url.ends_with("/forbidden") {
            Ok(())
        } else {
            Err(FetchError::Refused("host not allowed".into()))
        }
    }
}

#[test]
fn ureq_follows_no_redirect_on_its_own() {
    let config = catalog_agent().config().clone();
    assert_eq!(config.max_redirects(), 0);
    assert!(!config.http_status_as_error());
    assert!(config.proxy().is_none());
    assert_eq!(config.timeouts().global, Some(Duration::from_secs(60)));
}

#[test]
fn every_hop_is_checked_and_statuses_map_to_errors() {
    let server = serve();
    let (agent, base) = (catalog_agent(), server.base.as_str());
    let get = |p: &str, max| fetch_via(&agent, &format!("{base}{p}"), max, allow(base));
    assert_eq!(get("/ok", 4).unwrap(), b"body");
    assert_eq!(get("/to-ok", 4).unwrap(), b"body");
    assert_eq!(get("/missing", 4), Err(FetchError::NotFound));
    assert_eq!(get("/broken", 4), Err(FetchError::Http(500)));
    assert_eq!(get("/big", 4), Err(FetchError::TooLarge));
    assert_eq!(get("/endless", 4), Err(FetchError::TooLarge));
    assert!(matches!(get("/loop", 4), Err(FetchError::Refused(_))));
    assert!(matches!(
        get("/to-elsewhere", 4),
        Err(FetchError::Refused(_))
    ));
    // The refused hop was never requested.
    assert!(!server.heads().iter().any(|h| h.contains("/forbidden")));
    // `/loop` was asked for once per allowed hop, and no more.
    let loops = server
        .heads()
        .iter()
        .filter(|h| h.starts_with("get /loop "))
        .count();
    assert_eq!(loops, MAX_REDIRECTS + 1);
}
