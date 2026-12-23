//! `ureq`-backed [`HttpTransport`] for the API importers (Airtable, Notion).
//!
//! The engine has no HTTP client of its own. This one is https-only
//! (redirects included), never forwards the bearer token across a redirect
//! (`RedirectAuthHeaders::Never`, ureq's default, set explicitly), has
//! connect/read timeouts so a stalled server cannot pin the import worker,
//! and stops reading a body past [`MAX_IMPORT_RESPONSE_BYTES`].

use std::io::Read;
use std::time::Duration;

use jasper_import::http::{HttpRequest, HttpResponse, HttpTransport};
use jasper_import::{ImportError, Result};
use ureq::config::RedirectAuthHeaders;

/// Largest response accepted from an API (attachments included). Well under
/// the engine's 1 GiB contract cap: the whole body is held in memory.
pub const MAX_IMPORT_RESPONSE_BYTES: u64 = 200 * 1024 * 1024;

pub struct UreqTransport {
    agent: ureq::Agent,
    max_bytes: u64,
}

impl Default for UreqTransport {
    fn default() -> Self {
        Self::with_limit(MAX_IMPORT_RESPONSE_BYTES)
    }
}

impl UreqTransport {
    pub fn with_limit(max_bytes: u64) -> Self {
        Self {
            agent: agent(true),
            max_bytes,
        }
    }
}

/// Every limit of the import agent. `https_only` is a parameter only so the
/// tests can run the same agent against a plain-http loopback server.
fn agent(https_only: bool) -> ureq::Agent {
    let config = crate::http_agent::config()
        .https_only(https_only)
        .max_redirects(5)
        .redirect_auth_headers(RedirectAuthHeaders::Never)
        .timeout_connect(Some(Duration::from_secs(10)))
        // Per read, not total: a large attachment may legitimately take
        // minutes, but a silent server fails here.
        .timeout_per_read(Some(Duration::from_secs(60)))
        .user_agent(concat!("Jasper/", env!("CARGO_PKG_VERSION")))
        // HTTP error statuses are responses for the importer to interpret.
        .http_status_as_error(false)
        .build();
    if https_only {
        ureq::Agent::with_parts(
            config,
            ureq::unversioned::transport::DefaultConnector::new(),
            crate::webviewer::PublicResolver::default(),
        )
    } else {
        ureq::Agent::new_with_config(config)
    }
}

/// Refuse anything but https before ureq sees it, so the error is ours and
/// the test does not depend on ureq's wording. Not a network error either:
/// asking again cannot help.
fn check_url(url: &str) -> Result<()> {
    if url
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
    {
        Ok(())
    } else {
        Err(ImportError::InvalidData(
            "refusing a non-https request".to_string(),
        ))
    }
}

/// Read at most `max` bytes; one byte more is an error, and not a network
/// one: those are retried, which would download the whole body again.
pub fn read_capped(reader: impl Read, max: u64) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    reader
        .take(max + 1)
        .read_to_end(&mut body)
        .map_err(|e| ImportError::Network(e.to_string()))?;
    if body.len() as u64 > max {
        return Err(ImportError::InvalidData(format!(
            "response is larger than {max} bytes"
        )));
    }
    Ok(body)
}

impl UreqTransport {
    /// The request itself, the https check already done.
    fn send(&self, request: HttpRequest) -> Result<HttpResponse> {
        let net = |e: &dyn std::fmt::Display| ImportError::Network(e.to_string());
        let mut builder = ureq::http::Request::builder()
            .method(request.method.as_str())
            .uri(request.url.as_str());
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        // `()` sends no body at all, as ureq 2's `call()` did.
        let sent = match request.body {
            Some(body) => self.agent.run(builder.body(body).map_err(|e| net(&e))?),
            None => self.agent.run(builder.body(()).map_err(|e| net(&e))?),
        };
        let resp = sent.map_err(|e| net(&e))?;
        let status = resp.status().as_u16();
        // Every header in response order, names lowercased.
        let headers = resp
            .headers()
            .iter()
            .filter_map(|(name, v)| Some((name.as_str().to_owned(), v.to_str().ok()?.to_owned())))
            .collect();
        // `into_reader` has no limit of its own; `read_capped` is the cap.
        let body = read_capped(resp.into_body().into_reader(), self.max_bytes)?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

impl HttpTransport for UreqTransport {
    fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        check_url(&request.url)?;
        self.send(request)
    }
}

#[cfg(test)]
#[path = "http_tests.rs"]
mod loopback_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_plain_http_without_connecting() {
        let t = UreqTransport::default();
        for url in [
            "http://api.notion.com/v1/search",
            "file:///etc/passwd",
            "//x",
        ] {
            let err = t.request(HttpRequest::get(url)).unwrap_err();
            assert!(matches!(err, ImportError::InvalidData(_)), "{url}");
        }
    }

    #[test]
    fn caps_the_body_while_reading() {
        assert_eq!(read_capped(&b"abcd"[..], 4).unwrap(), b"abcd");
        assert!(matches!(
            read_capped(&b"abcde"[..], 4),
            Err(ImportError::InvalidData(_))
        ));
        // An endless body stops at the cap instead of filling memory.
        assert!(read_capped(std::io::repeat(b'x'), 1024).is_err());
    }
}
