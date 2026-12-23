//! HTTP transport abstraction for network-backed importers.
//!
//! The core crate ships no HTTP client: desktop hosts (the jasper app) and
//! mobile hosts (Swift / Kotlin via the FFI layer) inject their own stack
//! by implementing [`HttpTransport`]. Network importers — Notion API,
//! Airtable API, OneNote — accept a `&dyn HttpTransport` and are tested
//! against in-memory mock transports.
//!
//! This mirrors the transport-trait pattern already used by the jasper
//! sync engine's REST handshake.

use crate::error::{ImportError, Result};

/// Largest response body a transport should hand back, matching the
/// per-entry cap `zipio` applies to archive members. The body arrives
/// already in memory, so this crate cannot enforce it after the fact:
/// transports must stop reading past it (e.g. `reader.take(MAX + 1)` and
/// fail when the extra byte arrives) and return
/// [`ImportError::InvalidData`]: `Network` errors are retried, and the
/// answer would be as long again.
pub const MAX_RESPONSE_BYTES: u64 = 1 << 30;

/// Bytes of an error body decoded for the message snippet (300 chars of
/// at most 4 bytes each).
const ERROR_SNIPPET_BYTES: usize = 1_200;

/// One outbound HTTP request.
#[derive(Debug, Clone, Default)]
pub struct HttpRequest {
    /// HTTP method, uppercase (`GET`, `POST`, ...).
    pub method: String,
    /// Absolute URL.
    pub url: String,
    /// Header pairs in insertion order; duplicates allowed.
    pub headers: Vec<(String, String)>,
    /// Request body, when present.
    pub body: Option<Vec<u8>>,
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: "GET".into(),
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self {
            method: "POST".into(),
            url: url.into(),
            ..Default::default()
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    pub fn with_bearer(self, token: &str) -> Self {
        self.with_header("Authorization", format!("Bearer {token}"))
    }

    pub fn with_json_body(mut self, value: &serde_json::Value) -> Self {
        self.body = Some(serde_json::to_vec(value).expect("json serializes"));
        self.with_header("Content-Type", "application/json")
    }

    /// The first header matching `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// One inbound HTTP response.
#[derive(Debug, Clone, Default)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Header pairs in response order.
    pub headers: Vec<(String, String)>,
    /// Response body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// True for 2xx statuses.
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// First header matching `name` (case-insensitive).
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Body decoded as UTF-8 (lossy).
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// Body parsed as JSON.
    pub fn json(&self) -> Result<serde_json::Value> {
        serde_json::from_slice(&self.body)
            .map_err(|e| ImportError::Network(format!("invalid JSON response: {e}")))
    }

    /// Turn a non-2xx status into a descriptive [`ImportError::Network`].
    pub fn error_for_status(self) -> Result<Self> {
        if self.is_success() {
            Ok(self)
        } else {
            // Decode only a prefix: a huge error page should not be copied
            // whole just to keep 300 characters of it.
            let head = &self.body[..self.body.len().min(ERROR_SNIPPET_BYTES)];
            let snippet: String = String::from_utf8_lossy(head).chars().take(300).collect();
            Err(ImportError::Network(format!(
                "HTTP {}: {}",
                self.status, snippet
            )))
        }
    }
}

/// The host-supplied HTTP stack. Synchronous by design: hosts that are
/// async internally simply block the calling thread; importers run in a
/// worker thread or a dedicated task on the host side.
pub trait HttpTransport: Send + Sync {
    /// Execute one request. Transport-level failures (DNS, TLS, timeout)
    /// return [`ImportError::Network`]. A body longer than
    /// [`MAX_RESPONSE_BYTES`] returns [`ImportError::InvalidData`], and the
    /// implementation must refuse it while reading (a hostile server can
    /// otherwise stream an unbounded body into memory). HTTP error statuses
    /// are returned normally for the caller to interpret (or funneled through
    /// [`HttpResponse::error_for_status`]).
    fn request(&self, request: HttpRequest) -> Result<HttpResponse>;
}

static DEFAULT_HTTP_TRANSPORT: std::sync::Mutex<Option<std::sync::Arc<dyn HttpTransport>>> =
    std::sync::Mutex::new(None);

/// Install a process-wide fallback [`HttpTransport`] used by network importers
/// (`notion-api`, `airtable-api`, `onenote`) when a per-format transport has
/// not been installed.
pub fn set_default_transport(transport: std::sync::Arc<dyn HttpTransport>) {
    *DEFAULT_HTTP_TRANSPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(transport);
}

/// Clear the process-wide fallback [`HttpTransport`].
pub fn clear_default_transport() {
    *DEFAULT_HTTP_TRANSPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
}

/// Read the process-wide fallback [`HttpTransport`], if installed.
pub fn default_transport() -> Option<std::sync::Arc<dyn HttpTransport>> {
    DEFAULT_HTTP_TRANSPORT
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// A canned-response transport for tests.
pub struct MockTransport {
    #[allow(clippy::type_complexity)] // handler shape is the transport contract
    pub handler: Box<dyn Fn(&HttpRequest) -> Result<HttpResponse> + Send + Sync>,
}

impl MockTransport {
    pub fn new(
        handler: impl Fn(&HttpRequest) -> Result<HttpResponse> + Send + Sync + 'static,
    ) -> Self {
        Self {
            handler: Box::new(handler),
        }
    }

    /// Always respond with a JSON status/body.
    pub fn always_json(status: u16, value: serde_json::Value) -> Self {
        Self::new(move |_| {
            Ok(HttpResponse {
                status,
                headers: vec![("Content-Type".into(), "application/json".into())],
                body: serde_json::to_vec(&value).expect("json serializes"),
            })
        })
    }
}

impl HttpTransport for MockTransport {
    fn request(&self, request: HttpRequest) -> Result<HttpResponse> {
        (self.handler)(&request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_transport_roundtrip() {
        let transport = MockTransport::always_json(200, serde_json::json!({"ok": true}));
        let resp = transport
            .request(HttpRequest::get("https://example.test/api").with_bearer("tok"))
            .unwrap();
        assert!(resp.is_success());
        assert_eq!(resp.json().unwrap()["ok"], serde_json::Value::Bool(true));
        assert_eq!(resp.header("content-type"), Some("application/json"));

        let failing = MockTransport::always_json(500, serde_json::json!({"error": "x"}));
        let resp = failing.request(HttpRequest::get("x")).unwrap();
        assert!(!resp.is_success());
    }

    #[test]
    fn error_for_status_includes_body_snippet() {
        let resp = HttpResponse {
            status: 429,
            headers: Vec::new(),
            body: b"throttled".to_vec(),
        };
        let err = resp.error_for_status().unwrap_err();
        assert!(err.to_string().contains("429"));
        assert!(err.to_string().contains("throttled"));
    }

    #[test]
    fn error_snippet_is_bounded_and_survives_split_characters() {
        // A huge error body yields a 300-char snippet, and a multi-byte
        // character cut by the prefix bound decodes lossily, not by panic.
        let mut body = "\u{1F642}".repeat(1_000_000).into_bytes();
        body.insert(0, b'x');
        let resp = HttpResponse {
            status: 500,
            headers: Vec::new(),
            body,
        };
        let msg = resp.error_for_status().unwrap_err().to_string();
        let snippet = msg.split_once(": ").unwrap().1.split_once(": ").unwrap().1;
        assert_eq!(snippet.chars().count(), 300);
        assert!(snippet.starts_with('x'));
    }

    #[test]
    fn default_transport_fallback_roundtrip() {
        struct ClearGuard;
        impl Drop for ClearGuard {
            fn drop(&mut self) {
                clear_default_transport();
            }
        }
        let _guard = ClearGuard;
        let t = std::sync::Arc::new(MockTransport::always_json(
            200,
            serde_json::json!({"ok": 1}),
        ));
        set_default_transport(t);
        assert!(default_transport().is_some());
        clear_default_transport();
        assert!(default_transport().is_none());
    }
}
