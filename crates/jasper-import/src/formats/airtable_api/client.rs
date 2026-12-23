//! Airtable REST client driven by a host-injected [`HttpTransport`].
//!
//! Ports the reference `api-helpers.ts` request layer: every call is a GET
//! with the personal-access-token bearer header, Meta API traffic is spaced
//! at least [`META_MIN_INTERVAL`] apart, Data API (records) traffic honors
//! the documented 5 requests/second per base, and a 429 waits 30 seconds
//! (or `Retry-After`) and retries up to [`MAX_RATE_LIMIT_RETRIES`] times
//! before giving up. A server or connection failure is retried a few times
//! with a short, growing wait. Sleep and clock are injected so tests exercise the
//! throttle and retry paths without real waiting.

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::http::{HttpRequest, HttpResponse, HttpTransport};
use serde_json::Value as Json;
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

/// Root of every Airtable API path this client builds.
pub const API_ROOT: &str = "https://api.airtable.com";

/// Meta API prefix (bases and table schemas).
pub const META_API_BASE: &str = "https://api.airtable.com/v0/meta";

/// Minimum spacing between Meta API requests (the reference's
/// `RATE_LIMIT_DELAY` of 50 ms).
pub const META_MIN_INTERVAL: f64 = 0.05;

/// Minimum spacing between Data API requests: Airtable allows 5
/// requests/second per base.
pub const RECORDS_MIN_INTERVAL: f64 = 0.2;

/// Consecutive 429s tolerated before a persistently throttled or
/// over-scoped token surfaces an error (`MAX_RATE_LIMIT_RETRIES`).
pub const MAX_RATE_LIMIT_RETRIES: u32 = 5;

/// Airtable's documented per-429 wait when `Retry-After` is absent.
pub const RATE_LIMIT_WAIT_SECS: f64 = 30.0;

/// Longest server-requested `Retry-After` wait honored, in seconds.
pub const MAX_RETRY_AFTER_SECS: f64 = 120.0;

/// Retries of one request after a server (5xx, 408) or connection failure.
pub const MAX_TRANSIENT_RETRIES: u32 = 3;

/// Wait before the first of those retries, in seconds; doubles each time.
/// Whole-import tests sleep for real, so they get a token wait.
pub const TRANSIENT_WAIT_SECS: f64 = if cfg!(test) { 0.001 } else { 1.0 };

/// Seconds on the process clock. Injectable so tests advance time without
/// waiting.
pub type NowFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Pause for a number of seconds. Injectable; tests record and skip.
pub type SleepFn = Arc<dyn Fn(f64) -> f64 + Send + Sync>;

fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn default_sleep(seconds: f64) -> f64 {
    // `from_secs_f64` panics on infinity/overflow; never abort the import.
    if let Ok(duration) = std::time::Duration::try_from_secs_f64(seconds) {
        std::thread::sleep(duration);
    }
    seconds
}

/// Options for one records query (`selectRecords` in the reference).
#[derive(Debug, Default, Clone)]
pub struct RecordsQuery {
    /// Restrict to a view, by view id.
    pub view: Option<String>,
    /// Fields to return; an empty list omits the parameter (record ids
    /// still come back, which is all a view-membership probe needs).
    pub fields: Vec<String>,
    /// Cap the number of records fetched.
    pub max_records: Option<u32>,
}

/// The Airtable API surface this importer uses, over the injected transport.
pub struct AirtableClient<'a> {
    transport: &'a dyn HttpTransport,
    token: String,
    last_request: Cell<f64>,
    now: NowFn,
    sleep: SleepFn,
}

impl<'a> AirtableClient<'a> {
    /// A client using the real clock and thread sleeps.
    pub fn new(transport: &'a dyn HttpTransport, token: &str) -> Self {
        Self::with_time(
            transport,
            token,
            Arc::new(wall_clock),
            Arc::new(default_sleep),
        )
    }

    /// A client with injected time, for tests.
    pub fn with_time(
        transport: &'a dyn HttpTransport,
        token: &str,
        now: NowFn,
        sleep: SleepFn,
    ) -> Self {
        Self {
            transport,
            token: token.to_string(),
            last_request: Cell::new((now)()),
            now,
            sleep,
        }
    }

    /// All bases the token can read (`GET /v0/meta/bases`). Hosts use this
    /// to offer a base picker; the import itself targets one base id.
    pub fn fetch_bases(&self, ctx: &ImportContext) -> Result<Vec<Json>> {
        let response = self.request(ctx, &format!("{META_API_BASE}/bases"), true)?;
        Ok(response
            .get("bases")
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// A base's table schemas, including the per-view `visibleFieldIds`
    /// the plain schema omits.
    pub fn fetch_table_schema(&self, ctx: &ImportContext, base_id: &str) -> Result<Vec<Json>> {
        let url = format!(
            "{META_API_BASE}/bases/{}/tables?include[]=visibleFieldIds",
            encode_path_segment(base_id)
        );
        let response = self.request(ctx, &url, true)?;
        Ok(response
            .get("tables")
            .and_then(Json::as_array)
            .cloned()
            .unwrap_or_default())
    }

    /// Every record a query returns, following the `offset` pagination the
    /// Data API uses.
    pub fn select_records(
        &self,
        ctx: &ImportContext,
        base_id: &str,
        table_id_or_name: &str,
        query: &RecordsQuery,
    ) -> Result<Vec<Json>> {
        let mut records = Vec::new();
        let mut offset: Option<String> = None;
        // Offsets already followed: a server repeating or cycling offsets
        // would otherwise loop forever while `records` grows.
        const MAX_PAGES: usize = 10_000;
        let mut seen: HashSet<String> = HashSet::new();
        for _ in 0..MAX_PAGES {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let mut url = format!(
                "{API_ROOT}/v0/{}/{}?pageSize=100",
                encode_path_segment(base_id),
                encode_path_segment(table_id_or_name)
            );
            if let Some(view) = &query.view {
                url.push_str("&view=");
                url.push_str(&encode_query_value(view));
            }
            for field in &query.fields {
                url.push_str("&fields[]=");
                url.push_str(&encode_query_value(field));
            }
            if let Some(max) = query.max_records {
                url.push_str(&format!("&maxRecords={max}&pageSize={}", max.clamp(1, 100)));
            }
            if let Some(offset) = &offset {
                url.push_str("&offset=");
                url.push_str(&encode_query_value(offset));
            }
            let response = self.request(ctx, &url, false)?;
            records.extend(
                response
                    .get("records")
                    .and_then(Json::as_array)
                    .cloned()
                    .unwrap_or_default(),
            );
            match response.get("offset").and_then(Json::as_str) {
                Some(next) if seen.insert(next.to_string()) => offset = Some(next.to_string()),
                Some(_) => {
                    return Err(ImportError::Network(
                        "Airtable API error: pagination repeated an offset".into(),
                    ))
                }
                None => return Ok(records),
            }
        }
        Err(ImportError::Network(
            "Airtable API error: pagination exceeded maximum page limit".into(),
        ))
    }

    /// Download one attachment URL. Attachment storage is pre-signed and
    /// takes no auth header; a single attempt, matching the reference (a
    /// failed download falls back to the remote URL in the note).
    pub fn download_attachment(&self, ctx: &ImportContext, url: &str) -> Result<HttpResponse> {
        if ctx.should_stop() {
            return Err(ImportError::Cancelled);
        }
        self.transport.request(HttpRequest::get(url))
    }

    /// One GET with bearer auth, throttling, and retries (429, server and
    /// connection failures). Returns the parsed JSON body of a successful
    /// response.
    fn request(&self, ctx: &ImportContext, url: &str, meta: bool) -> Result<Json> {
        let request = HttpRequest::get(url)
            .with_bearer(&self.token)
            .with_header("Content-Type", "application/json");
        let min_interval = if meta {
            META_MIN_INTERVAL
        } else {
            RECORDS_MIN_INTERVAL
        };

        let mut attempt: u32 = 1;
        let mut transient: u32 = 0;
        loop {
            self.throttle(ctx, min_interval)?;
            let response = self.transport.request(request.clone());
            let failed = match &response {
                Ok(response) => response.status == 408 || response.status >= 500,
                Err(error) => !error.is_cancelled(),
            };
            if failed && transient < MAX_TRANSIENT_RETRIES {
                let backoff = TRANSIENT_WAIT_SECS * f64::from(1u32 << transient);
                let asked = response.as_ref().ok().and_then(retry_after);
                transient += 1;
                ctx.status(format!(
                    "Airtable did not answer; retrying ({transient}/{MAX_TRANSIENT_RETRIES})"
                ));
                (self.sleep)(asked.unwrap_or(backoff));
                if ctx.should_stop() {
                    return Err(ImportError::Cancelled);
                }
                continue;
            }
            let response = response?;

            if response.status != 429 {
                if response.status >= 400 {
                    let head = &response.body[..response.body.len().min(1_200)];
                    let snippet: String = String::from_utf8_lossy(head).chars().take(300).collect();
                    let detail = if snippet.is_empty() {
                        format!("HTTP {}", response.status)
                    } else {
                        snippet
                    };
                    return Err(ImportError::Network(format!(
                        "Airtable API error: {detail}"
                    )));
                }
                return response.json();
            }

            // Rate limited: Airtable requires a 30 second wait (or whatever
            // Retry-After asks for) before the next attempt.
            if attempt >= MAX_RATE_LIMIT_RETRIES {
                return Err(ImportError::Network(format!(
                    "Airtable API error: still rate limited after {MAX_RATE_LIMIT_RETRIES} attempts"
                )));
            }
            let wait = retry_after(&response).unwrap_or(RATE_LIMIT_WAIT_SECS);
            ctx.status(format!(
                "Rate limited by Airtable; waiting {wait:.0}s (attempt {attempt}/{MAX_RATE_LIMIT_RETRIES})"
            ));
            (self.sleep)(wait);
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            attempt += 1;
        }
    }

    /// Hold requests at least `min_interval` apart.
    fn throttle(&self, ctx: &ImportContext, min_interval: f64) -> Result<()> {
        let now = (self.now)();
        let since = now - self.last_request.get();
        if since < min_interval {
            (self.sleep)(min_interval - since);
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
        }
        self.last_request.set((self.now)());
        Ok(())
    }
}

/// The wait a response asks for, in seconds. Server-controlled: `inf` or a
/// huge value would panic in `Duration::from_secs_f64` or park the import
/// for years, so it is capped.
fn retry_after(response: &HttpResponse) -> Option<f64> {
    response
        .header("retry-after")
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|s| *s > 0.0)
        .map(|s| s.min(MAX_RETRY_AFTER_SECS))
}

/// Percent-encode a query value (values only; the `[]` in array keys stays
/// literal, matching the reference's raw `include[]` / `fields[]` keys).
pub fn encode_query_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Encode one path segment (base/table ids are plain alphanumerics, but a
/// caller-supplied table name may carry spaces or slashes).
fn encode_path_segment(segment: &str) -> String {
    encode_query_value(segment)
}
