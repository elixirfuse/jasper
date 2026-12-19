//! Microsoft Graph client driven by a host-injected [`HttpTransport`]
//! (port of the reference `onenote.ts` fetch/retry machinery, minus the
//! UI-bound parts).
//!
//! Every call goes out with an `Authorization: Bearer` header. The retry
//! policy mirrors the reference importer:
//!
//! - refusals that cannot change on retry (403/404, scope refused `40004`)
//!   fail at once;
//! - a rejected token (401, `InvalidAuthenticationToken`, `40001`) fails
//!   at once with a message telling the host to refresh — OAuth stays
//!   host-side in this crate (see the module docs in [`super`]);
//! - throttling (429 or OneNote code `20166`) waits `Retry-After` seconds
//!   (default 60) and retries, bounded by [`MAX_THROTTLE_WAITS`]; without
//!   a run context (background reads) it refuses at once;
//! - everything else (bare 400s, 5xx, transport errors) retries up to
//!   [`MAX_RETRY_ATTEMPTS`] total attempts.
//!
//! Tests inject a no-op sleeper, so throttle waits exercise without
//! real pauses.

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::http::{HttpRequest, HttpResponse, HttpTransport};
use serde_json::Value as Json;
use std::cell::Cell;
use std::sync::Arc;

/// Root of every Graph path this client builds.
pub(crate) const GRAPH_ROOT: &str = "https://graph.microsoft.com/v1.0";

/// Total attempts per request before a transient failure is reported
/// (matching the reference `MAX_RETRY_ATTEMPTS`).
pub(crate) const MAX_RETRY_ATTEMPTS: u32 = 5;

/// Bounded number of throttle waits per request. The reference retries
/// throttled requests for as long as the API keeps answering 429; this
/// portable core runs on a synchronous worker thread, so the wait count
/// is capped instead.
pub(crate) const MAX_THROTTLE_WAITS: u32 = 5;

/// Seconds to wait on a throttle answer that carries no `Retry-After`
/// (OneNote currently never sends the header).
pub(crate) const DEFAULT_THROTTLE_WAIT_SECS: f64 = 60.0;

/// OneNote reports throttling with this code, sometimes without an HTTP
/// 429.
pub(crate) const THROTTLED_CODE: &str = "20166";

/// The OAuth token was not granted the scopes the notebooks need.
pub(crate) const SCOPE_REFUSED_CODE: &str = "40004";

/// Microsoft Graph caps section-page requests at 100.
pub(crate) const PAGES_PER_REQUEST: usize = 100;

/// Pacing between attachment downloads: grow after throttling, shrink
/// after clean downloads.
const ATTACHMENT_SPACING_STEP_MS: f64 = 500.0;
const MAX_ATTACHMENT_SPACING_MS: f64 = 3000.0;

/// Pause for a number of seconds. Injectable; tests record and skip.
pub type SleepFn = Arc<dyn Fn(f64) + Send + Sync>;

/// Maximum seconds we ever honor from a server-supplied `Retry-After` header.
const MAX_RETRY_AFTER_SECS: f64 = 60.0;
const MAX_PAGES: usize = 10_000;

pub(crate) fn default_sleep(seconds: f64) {
    if !seconds.is_finite() || seconds <= 0.0 {
        return;
    }
    let clamped = seconds.min(MAX_RETRY_AFTER_SECS);
    if let Ok(dur) = std::time::Duration::try_from_secs_f64(clamped) {
        std::thread::sleep(dur);
    }
}

/// Only send Microsoft Graph OAuth bearer tokens to `https://graph.microsoft.com/`.
fn is_graph_api_url(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..host_end];
    authority.eq_ignore_ascii_case("graph.microsoft.com")
}

/// The OneNote surface of Microsoft Graph, over the injected transport.
pub(crate) struct GraphClient<'a> {
    transport: &'a dyn HttpTransport,
    token: String,
    sleep: SleepFn,
    /// Milliseconds to pause before each attachment download. Grows when
    /// Graph throttles, shrinks after clean downloads.
    throttle_spacing_ms: Cell<f64>,
}

impl<'a> GraphClient<'a> {
    /// A client using the real clock and thread sleeps.
    pub(crate) fn new(transport: &'a dyn HttpTransport, token: &str) -> Self {
        Self::with_time(transport, token, Arc::new(default_sleep))
    }

    /// A client with an injected sleeper, for tests.
    pub(crate) fn with_time(transport: &'a dyn HttpTransport, token: &str, sleep: SleepFn) -> Self {
        Self {
            transport,
            token: token.to_string(),
            sleep,
            throttle_spacing_ms: Cell::new(0.0),
        }
    }

    /// Current spacing between attachment downloads, in milliseconds.
    #[cfg(test)]
    pub(crate) fn throttle_spacing_ms(&self) -> f64 {
        self.throttle_spacing_ms.get()
    }

    /// Send one request with the auth header and the retry policy.
    /// `ctx` present means "this runs inside an import and may wait";
    /// `None` means a background/picker read that must fail fast on
    /// throttling.
    pub(crate) fn send(&self, ctx: Option<&ImportContext>, url: &str) -> Result<HttpResponse> {
        let mut attempt: u32 = 0;
        let mut throttle_waits: u32 = 0;
        loop {
            if attempt >= MAX_RETRY_ATTEMPTS {
                return Err(ImportError::Network(
                    "Exceeded maximum retry attempts fetching OneNote data".to_string(),
                ));
            }

            if !is_graph_api_url(url) {
                return Err(ImportError::Network(
                    "refusing to send Graph OAuth token to non-graph.microsoft.com URL".into(),
                ));
            }
            let request = HttpRequest::get(url).with_bearer(&self.token);
            let response = match self.transport.request(request) {
                Ok(response) => response,
                Err(transport_error) => {
                    // Attachments and pages occasionally just fail at the
                    // transport level; the reference retries those too.
                    if attempt + 1 >= MAX_RETRY_ATTEMPTS {
                        return Err(transport_error);
                    }
                    attempt += 1;
                    continue;
                }
            };

            if response.is_success() {
                return Ok(response);
            }

            let (code, message) = graph_error_fields(&response);

            // The access token expired, was revoked, or never had the
            // scopes: refreshing it is the host's job (OAuth lives
            // host-side in this crate).
            if response.status == 401
                || code.as_deref() == Some("InvalidAuthenticationToken")
                || code.as_deref() == Some("40001")
            {
                return Err(ImportError::Network(format!(
                    "OneNote rejected the access token (HTTP {}, code {}) — \
                     refresh the token in format_options[\"onenote\"][\"token\"] \
                     and re-run",
                    response.status,
                    code.unwrap_or_else(|| "unknown".into()),
                )));
            }

            if response.status == 429 || code.as_deref() == Some(THROTTLED_CODE) {
                if ctx.is_none() {
                    // Background reads cannot wait; fail visibly now.
                    return Err(ImportError::Network(format!(
                        "rate limited by OneNote (HTTP {})",
                        response.status
                    )));
                }
                if throttle_waits >= MAX_THROTTLE_WAITS {
                    return Err(ImportError::Network(format!(
                        "still rate limited by OneNote after {MAX_THROTTLE_WAITS} \
                         waits (HTTP {})",
                        response.status
                    )));
                }
                let wait = retry_after_seconds(&response).unwrap_or(DEFAULT_THROTTLE_WAIT_SECS);
                ctx.expect("checked above").status(format!(
                    "rate limited by OneNote; waiting {}s before retrying",
                    wait as u64
                ));
                self.grow_attachment_spacing();
                (self.sleep)(wait);
                if ctx.is_some_and(|c| c.should_stop()) {
                    return Err(ImportError::Cancelled);
                }
                throttle_waits += 1;
                continue;
            }

            // A refusal, or a refused scope, will not change on retry —
            // but OneNote does return transient bare 400s for page
            // requests, so everything else falls through to the budget.
            if response.status == 403
                || response.status == 404
                || code.as_deref() == Some(SCOPE_REFUSED_CODE)
            {
                return Err(ImportError::Network(describe_graph_failure(
                    &response, &code, &message,
                )));
            }

            if attempt + 1 >= MAX_RETRY_ATTEMPTS {
                return Err(ImportError::Network(describe_graph_failure(
                    &response, &code, &message,
                )));
            }
            attempt += 1;
        }
    }

    /// A page's HTML+InkML body as text.
    pub(crate) fn fetch_text(&self, ctx: &ImportContext, url: &str) -> Result<String> {
        let response = self.send(Some(ctx), url)?;
        Ok(response.text())
    }

    /// One attachment resource, paced by the throttle spacing.
    pub(crate) fn download_attachment(
        &self,
        ctx: &ImportContext,
        url: &str,
        name: &str,
    ) -> Result<Vec<u8>> {
        let spacing_ms = self.throttle_spacing_ms.get();
        if spacing_ms > 0.0 {
            (self.sleep)(spacing_ms / 1000.0);
        }
        ctx.status(format!("Downloading {name}"));
        let response = self.send(Some(ctx), url)?;
        // Release one step of spacing for the clean download, from
        // whatever the (possibly just-grown) spacing is now.
        let after = self.throttle_spacing_ms.get();
        self.throttle_spacing_ms
            .set((after - ATTACHMENT_SPACING_STEP_MS).max(0.0));
        Ok(response.body)
    }

    /// Every page of a Graph list endpoint, following `@odata.nextLink`
    /// links through the same retry policy. A loop, not recursion: the
    /// links come from the server, which could hand out fresh ones forever
    /// (one stack frame each) or point back at a page already read.
    pub(crate) fn fetch_wrapped(
        &self,
        ctx: Option<&ImportContext>,
        url: &str,
        out: &mut Vec<Json>,
    ) -> Result<()> {
        let mut seen = std::collections::HashSet::new();
        let mut url = url.to_string();
        loop {
            if ctx.is_some_and(|ctx| ctx.should_stop()) {
                return Err(ImportError::Cancelled);
            }
            if seen.len() >= MAX_PAGES {
                return Err(ImportError::Network(
                    "Graph pagination exceeded maximum page limit".into(),
                ));
            }
            seen.insert(url.clone());
            let response = self.send(ctx, &url)?;
            let value: Json = serde_json::from_slice(&response.body)
                .map_err(|e| ImportError::Network(format!("invalid JSON response: {e}")))?;
            let items = value
                .get("value")
                .and_then(Json::as_array)
                .ok_or_else(|| {
                    ImportError::Network("Expected response to have a 'value' property".to_string())
                })?
                .clone();
            out.extend(items);
            let Some(next) = value.get("@odata.nextLink").and_then(Json::as_str) else {
                return Ok(());
            };
            if seen.contains(next) {
                return Err(ImportError::Network(
                    "Graph pagination did not advance (repeated @odata.nextLink)".into(),
                ));
            }
            url = next.to_string();
        }
    }

    fn grow_attachment_spacing(&self) {
        let grown = (self.throttle_spacing_ms.get() + ATTACHMENT_SPACING_STEP_MS)
            .min(MAX_ATTACHMENT_SPACING_MS);
        self.throttle_spacing_ms.set(grown);
    }
}

/// `(code, message)` out of a Graph error body, either possibly absent
/// (the body may be empty or non-JSON).
fn graph_error_fields(response: &HttpResponse) -> (Option<String>, String) {
    let value = match response.json() {
        Ok(value) => value,
        Err(_) => return (None, String::new()),
    };
    let error = value.get("error");
    (
        error
            .and_then(|e| e.get("code"))
            .and_then(Json::as_str)
            .map(str::to_string),
        error
            .and_then(|e| e.get("message"))
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string(),
    )
}

fn describe_graph_failure(response: &HttpResponse, code: &Option<String>, message: &str) -> String {
    let detail = if message.is_empty() {
        let head = &response.body[..response.body.len().min(1_200)];
        String::from_utf8_lossy(head).chars().take(300).collect()
    } else {
        message.to_string()
    };
    format!(
        "OneNote returned {}{}: {detail}",
        response.status,
        code.as_deref()
            .map(|c| format!(" ({c})"))
            .unwrap_or_default(),
    )
}

/// `Retry-After` as seconds, when the header carries a finite non-negative
/// number (clamped to [`MAX_RETRY_AFTER_SECS`]).
fn retry_after_seconds(response: &HttpResponse) -> Option<f64> {
    response
        .header("retry-after")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| s.is_finite() && *s >= 0.0)
        .map(|s| s.min(MAX_RETRY_AFTER_SECS))
}

/// Percent-encode a query value the way the reference's
/// `URLSearchParams` does (`application/x-www-form-urlencoded`): space
/// becomes `+`, everything outside the unreserved set becomes `%XX`.
pub(crate) fn form_url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(*byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// Build a query string from `(key, value)` pairs, in order.
pub(crate) fn query_string(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", form_url_encode(k), form_url_encode(v)))
        .collect::<Vec<_>>()
        .join("&")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_encoding_matches_url_search_params() {
        // The reference pagination test asserts %24 shapes.
        assert_eq!(form_url_encode("$skip"), "%24skip");
        assert_eq!(
            form_url_encode("lastModifiedDateTime DESC"),
            "lastModifiedDateTime+DESC"
        );
        assert_eq!(
            form_url_encode("sections($select=id,displayName)"),
            "sections%28%24select%3Did%2CdisplayName%29"
        );
        assert_eq!(form_url_encode("pagelevel"), "pagelevel");
        assert_eq!(form_url_encode("true"), "true");
    }

    #[test]
    fn query_pairs_join_in_order() {
        assert_eq!(
            query_string(&[("$top", "100"), ("pagelevel", "true")]),
            "%24top=100&pagelevel=true"
        );
    }
}
