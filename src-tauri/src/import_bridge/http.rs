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
        let agent = ureq::AgentBuilder::new()
            .https_only(true)
            .redirects(5)
            .redirect_auth_headers(ureq::RedirectAuthHeaders::Never)
            .timeout_connect(Duration::from_secs(10))
            // Per read, not total: a large attachment may legitimately take
            // minutes, but a silent server fails here.
            .timeout_read(Duration::from_secs(60))
            .user_agent(concat!("Jasper/", env!("CARGO_PKG_VERSION")))
            .build();
        Self { agent, max_bytes }
    }
}

/// Refuse anything but https before ureq sees it, so the error is ours and
/// the test does not depend on ureq's wording.
fn check_url(url: &str) -> Result<()> {
    if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        Ok(())
    } else {
        Err(ImportError::Network(
            "refusing a non-https request".to_string(),
        ))
    }
}

/// Read at most `max` bytes; one byte more is an error.
pub fn read_capped(reader: impl Read, max: u64) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    reader
        .take(max + 1)
        .read_to_end(&mut body)
        .map_err(|e| ImportError::Network(e.to_string()))?;
    if body.len() as u64 > max {
        return Err(ImportError::Network(format!(
            "response is larger than {max} bytes"
        )));
    }
    Ok(body)
}

impl HttpTransport for UreqTransport {
    fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        check_url(&request.url)?;
        let mut req = self.agent.request(&request.method, &request.url);
        for (name, value) in &request.headers {
            req = req.set(name, value);
        }
        let sent = match &request.body {
            Some(body) => req.send_bytes(body),
            None => req.call(),
        };
        // HTTP error statuses are responses for the importer to interpret.
        let resp = match sent {
            Ok(resp) | Err(ureq::Error::Status(_, resp)) => resp,
            Err(e) => return Err(ImportError::Network(e.to_string())),
        };
        let status = resp.status();
        let headers = resp
            .headers_names()
            .into_iter()
            .filter_map(|name| resp.header(&name).map(|v| (name.clone(), v.to_string())))
            .collect();
        let body = read_capped(resp.into_reader(), self.max_bytes)?;
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }
}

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
            assert!(matches!(err, ImportError::Network(_)), "{url}");
        }
    }

    #[test]
    fn caps_the_body_while_reading() {
        assert_eq!(read_capped(&b"abcd"[..], 4).unwrap(), b"abcd");
        assert!(read_capped(&b"abcde"[..], 4).is_err());
        // An endless body stops at the cap instead of filling memory.
        assert!(read_capped(std::io::repeat(b'x'), 1024).is_err());
    }
}
