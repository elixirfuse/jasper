//! Notion REST client driven by a host-injected [`HttpTransport`].
//!
//! Every network call funnels through [`NotionClient::send_with_retry`],
//! which adds the auth and version headers, runs the request budget
//! scheduler, and retries the transient failures the API documents
//! (429/408/5xx and Retry-After) with bounded backoff. Tests inject a
//! no-op sleeper plus a controllable clock, so throttle behavior is
//! exercised without real waiting.

use crate::context::ImportContext;
use crate::error::{ImportError, Result};
use crate::http::{HttpRequest, HttpResponse, HttpTransport};
use serde_json::{Map, Value, Value as Json};
use std::cell::Cell;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The Notion API version this importer speaks (must be sent verbatim).
pub const NOTION_VERSION: &str = "2025-09-03";

/// Root of every API path this client builds.
pub const API_ROOT: &str = "https://api.notion.com/v1";

/// Bounded retries before a transient failure is reported (matching the
/// reference importer's `MAX_RETRIES`).
pub const MAX_RETRIES: u32 = 3;

/// Seconds between attachment download attempts.
pub const MAX_ATTACHMENT_RETRIES: u32 = 3;

/// Longest server-requested `Retry-After` wait honored, in seconds.
pub const MAX_RETRY_AFTER_SECS: f64 = 60.0;

/// Error codes the API answers with when a retry could succeed.
const RETRYABLE_CODES: [&str; 7] = [
    "rate_limited",
    "service_overload",
    "internal_server_error",
    "service_unavailable",
    "gateway_timeout",
    "notionhq_client_request_timeout",
    "notionhq_client_response_error",
];

/// Seconds on the process clock. Injectable so tests advance time without
/// waiting.
pub type NowFn = Arc<dyn Fn() -> f64 + Send + Sync>;

/// Pause for a number of seconds. Injectable; tests record and skip.
pub type SleepFn = Arc<dyn Fn(f64) + Send + Sync>;

fn wall_clock() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Allows a short burst, then limits sustained traffic to Notion's
/// documented rate. A 429 (or an unexplained stall) blocks new requests
/// until the cooldown ends.
pub(crate) struct RequestScheduler {
    rate: f64,
    capacity: f64,
    tokens: Cell<f64>,
    last_refill: Cell<f64>,
    blocked_until: Cell<f64>,
    now: NowFn,
    sleep: SleepFn,
}

impl RequestScheduler {
    pub fn new(now: NowFn, sleep: SleepFn) -> Self {
        let start = now();
        Self {
            rate: 3.0,
            capacity: 100.0,
            tokens: Cell::new(100.0),
            last_refill: Cell::new(start),
            blocked_until: Cell::new(0.0),
            now,
            sleep,
        }
    }

    /// Block until a request slot frees up.
    pub fn wait_for_turn(&self) {
        loop {
            let now = (self.now)();
            let blocked_for = self.blocked_until.get() - now;
            if blocked_for > 0.0 {
                (self.sleep)(blocked_for);
                continue;
            }

            let elapsed = (now - self.last_refill.get()).max(0.0);
            self.tokens
                .set((self.tokens.get() + elapsed * self.rate).min(self.capacity));
            self.last_refill.set(now);

            let tokens = self.tokens.get();
            if tokens >= 1.0 {
                self.tokens.set(tokens - 1.0);
                return;
            }
            // Sleep a hair past the exact shortfall: refilling by elapsed
            // time alone converges asymptotically (each refill rounds just
            // under one token) and never lets the loop exit.
            let needed = (1.0 - tokens) / self.rate;
            (self.sleep)(needed * (1.0 + f64::EPSILON * 64.0) + 1e-6);
        }
    }

    /// A 429 answered with `Retry-After`.
    pub fn rate_limited(&self, retry_after: Option<&str>) {
        let seconds = parse_retry_after(retry_after).unwrap_or(0.0);
        self.overloaded(seconds);
    }

    /// Notion may stall instead of answering 429 when overloaded.
    pub fn overloaded(&self, cooldown_secs: f64) {
        self.tokens.set(0.0);
        let now = (self.now)();
        let until = (self.blocked_until.get()).max(now + cooldown_secs);
        self.blocked_until.set(until);
        self.last_refill.set(until);
    }
}

fn default_sleep(seconds: f64) {
    // `from_secs_f64` panics on infinity/overflow; never let a computed
    // wait abort the import.
    if let Ok(duration) = std::time::Duration::try_from_secs_f64(seconds) {
        std::thread::sleep(duration);
    }
}

/// The Notion API surface this importer uses, over the injected transport.
pub(crate) struct NotionClient<'a> {
    transport: &'a dyn HttpTransport,
    token: String,
    scheduler: RequestScheduler,
    /// Total requests handed to the transport (observability; tests).
    requests_sent: AtomicU64,
}

impl<'a> NotionClient<'a> {
    /// A client using the real clock and thread sleeps.
    pub fn new(transport: &'a dyn HttpTransport, token: &str) -> Self {
        Self::with_time(
            transport,
            token,
            Arc::new(default_sleep),
            Arc::new(wall_clock),
        )
    }

    /// A client with injected time, for tests.
    pub fn with_time(
        transport: &'a dyn HttpTransport,
        token: &str,
        sleep: SleepFn,
        now: NowFn,
    ) -> Self {
        Self {
            transport,
            token: token.to_string(),
            scheduler: RequestScheduler::new(now, sleep),
            requests_sent: AtomicU64::new(0),
        }
    }

    /// How many requests reached the transport so far.
    #[allow(dead_code)] // diagnostics accessor
    pub fn requests_sent(&self) -> u64 {
        self.requests_sent.load(Ordering::Relaxed)
    }

    /// One API call with headers, scheduling, and bounded retries. Returns
    /// the parsed JSON body of a successful response.
    pub fn call(
        &self,
        ctx: &ImportContext,
        method: &str,
        path_and_query: &str,
        body: Option<&Json>,
    ) -> Result<Json> {
        let mut request = HttpRequest {
            method: method.to_string(),
            url: format!("{API_ROOT}{path_and_query}"),
            headers: vec![
                ("Authorization".into(), format!("Bearer {}", self.token)),
                ("Notion-Version".into(), NOTION_VERSION.into()),
            ],
            body: None,
        };
        if let Some(body) = body {
            request.body = Some(serde_json::to_vec(body).expect("json serializes"));
            request
                .headers
                .push(("Content-Type".into(), "application/json".into()));
        }
        let response = self.send_with_retry(ctx, request)?;
        response.json()
    }

    pub fn get(&self, ctx: &ImportContext, path_and_query: &str) -> Result<Json> {
        self.call(ctx, "GET", path_and_query, None)
    }

    pub fn post(&self, ctx: &ImportContext, path_and_query: &str, body: &Json) -> Result<Json> {
        self.call(ctx, "POST", path_and_query, Some(body))
    }

    /// Send one request, retrying the transient failures with backoff.
    /// Honors `Retry-After`; cancellation during the wait re-raises the
    /// failure so callers see the original cause.
    fn send_with_retry(&self, ctx: &ImportContext, request: HttpRequest) -> Result<HttpResponse> {
        let mut attempt: u32 = 0;
        loop {
            self.scheduler.wait_for_turn();
            self.requests_sent.fetch_add(1, Ordering::Relaxed);
            let response = match self.transport.request(request.clone()) {
                Ok(response) => response,
                Err(transport_error) => {
                    // Transport-level failure (timeout, refused): a retry
                    // can succeed, up to the same bounded budget.
                    if attempt >= MAX_RETRIES {
                        return Err(ImportError::Network(format!(
                            "gave up after {MAX_RETRIES} retries: {transport_error}"
                        )));
                    }
                    let wait = backoff_seconds(attempt);
                    let message = format!(
                        "request failed; retrying in {}s (attempt {}/{MAX_RETRIES})",
                        wait as u64,
                        attempt + 1
                    );
                    ctx.status(message);
                    (self.scheduler.sleep)(wait);
                    if ctx.should_stop() {
                        return Err(transport_error);
                    }
                    attempt += 1;
                    continue;
                }
            };

            let status = response.status;
            if response.is_success() {
                return Ok(response);
            }

            let (code, message) = error_fields(&response);
            if status == 429 || status == 529 {
                self.scheduler.rate_limited(response.header("retry-after"));
            }

            if !is_retryable(status, code.as_deref(), &message) {
                return Err(ImportError::Network(format!(
                    "Notion API {status}: {}",
                    if message.is_empty() {
                        code.unwrap_or_else(|| response.text())
                    } else {
                        message
                    }
                )));
            }

            if attempt >= MAX_RETRIES {
                let rate_limited = status == 429 || code.as_deref() == Some("rate_limited");
                return Err(ImportError::Network(if rate_limited {
                    format!(
                        "still rate limited after {MAX_RETRIES} retries; give Notion a moment and re-run"
                    )
                } else {
                    format!(
                        "gave up after {MAX_RETRIES} retries: {status} {message}",
                        message = if message.is_empty() {
                            code.unwrap_or_default()
                        } else {
                            message
                        }
                    )
                }));
            }

            let wait = retry_after_seconds(&response).unwrap_or_else(|| backoff_seconds(attempt));
            ctx.status(format!(
                "retrying in {}s (attempt {}/{MAX_RETRIES})",
                wait as u64,
                attempt + 1
            ));
            (self.scheduler.sleep)(wait);
            if ctx.should_stop() {
                return Err(ImportError::Network(format!(
                    "Notion API {status}: {message}"
                )));
            }
            attempt += 1;
        }
    }

    /// Download one attachment URL (presigned storage, no auth headers)
    /// with the attachment-specific retry policy.
    pub fn download(
        &self,
        ctx: &ImportContext,
        url: &str,
        notion_hosted: bool,
    ) -> Result<HttpResponse> {
        let mut attempt: u32 = 0;
        // A dropped connection loses a Notion file for good. An external one
        // keeps its link in the note, and a dead host would cost a timeout
        // per attempt, so it gets a single retry.
        let connection_retries = if notion_hosted {
            MAX_ATTACHMENT_RETRIES
        } else {
            1
        };
        loop {
            let response = match self.transport.request(HttpRequest::get(url)) {
                Ok(response) => response,
                // Only network trouble can pass; a body over the host's size
                // limit would be downloaded again for the same answer.
                Err(error @ ImportError::Network(_)) if attempt < connection_retries => {
                    let wait = backoff_seconds(attempt);
                    ctx.status(format!(
                        "download failed; retrying in {}s (attempt {}/{connection_retries})",
                        wait as u64,
                        attempt + 1
                    ));
                    (self.scheduler.sleep)(wait);
                    if ctx.should_stop() {
                        return Err(error);
                    }
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if attempt >= MAX_ATTACHMENT_RETRIES
                || !worth_another_try(response.status, notion_hosted)
            {
                return Ok(response);
            }
            let wait = backoff_seconds(attempt);
            ctx.status(format!(
                "download failed (HTTP {}); retrying in {}s (attempt {}/{MAX_ATTACHMENT_RETRIES})",
                response.status,
                wait as u64,
                attempt + 1
            ));
            (self.scheduler.sleep)(wait);
            if ctx.should_stop() {
                return Ok(response);
            }
            attempt += 1;
        }
    }

    /// One page of `POST /search`.
    pub fn search_page(&self, ctx: &ImportContext, cursor: Option<&str>) -> Result<ListPage> {
        let mut body = Map::new();
        body.insert("page_size".into(), Json::from(100));
        if let Some(cursor) = cursor {
            body.insert("start_cursor".into(), Json::from(cursor));
        }
        let response = self.post(ctx, "/search", &Json::Object(body))?;
        ListPage::from_response(&response)
    }

    /// All search results, following pagination.
    pub fn search_all(&self, ctx: &ImportContext, out: &mut Vec<Json>) -> Result<()> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let page = self.search_page(ctx, cursor.as_deref())?;
            out.extend(page.results);
            if !page.has_more {
                return Ok(());
            }
            cursor = Some(next_cursor(&mut seen, page.next_cursor)?);
        }
    }

    /// All children of a block, following pagination.
    pub fn block_children_all(
        &self,
        ctx: &ImportContext,
        block_id: &str,
        out: &mut Vec<Json>,
    ) -> Result<()> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let mut path = format!("/blocks/{block_id}/children?page_size=100");
            if let Some(c) = cursor.as_deref() {
                path.push_str(&format!("&start_cursor={c}"));
            }
            let response = self.get(ctx, &path)?;
            let page = ListPage::from_response(&response)?;
            // Partial blocks lack a type and cannot be converted.
            out.extend(page.results.into_iter().filter(|b| block_type(b).is_some()));
            if !page.has_more {
                return Ok(());
            }
            cursor = Some(next_cursor(&mut seen, page.next_cursor)?);
        }
    }

    /// All pages (rows) of a data source, following pagination.
    pub fn query_data_source_all(
        &self,
        ctx: &ImportContext,
        data_source_id: &str,
        out: &mut Vec<Json>,
    ) -> Result<()> {
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        loop {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let mut body = Map::new();
            body.insert("page_size".into(), Json::from(100));
            if let Some(c) = cursor.as_deref() {
                body.insert("start_cursor".into(), Json::from(c));
            }
            let response = self.post(
                ctx,
                &format!("/data_sources/{data_source_id}/query"),
                &Json::Object(body),
            )?;
            let page = ListPage::from_response(&response)?;
            // Rows come back as page objects; partial pages lack properties.
            out.extend(
                page.results
                    .into_iter()
                    .filter(|p| p.get("object").and_then(Value::as_str) == Some("page")),
            );
            if !page.has_more {
                return Ok(());
            }
            cursor = Some(next_cursor(&mut seen, page.next_cursor)?);
        }
    }
}

impl NotionClient<'_> {
    /// Every page id of one relation property. Page objects carry only the
    /// first 25 and say `has_more`.
    pub fn relation_ids(
        &self,
        ctx: &ImportContext,
        page_id: &str,
        property_id: &str,
    ) -> Result<Vec<String>> {
        /// 100 ids each; a server that never stops is cut off here.
        const MAX_RELATION_PAGES: usize = 200;
        let property = encode_property_id(property_id);
        let mut ids = Vec::new();
        let mut cursor: Option<String> = None;
        let mut seen = HashSet::new();
        for _ in 0..MAX_RELATION_PAGES {
            if ctx.should_stop() {
                return Err(ImportError::Cancelled);
            }
            let mut path = format!("/pages/{page_id}/properties/{property}?page_size=100");
            if let Some(c) = cursor.as_deref() {
                path.push_str(&format!("&start_cursor={c}"));
            }
            let page = ListPage::from_response(&self.get(ctx, &path)?)?;
            ids.extend(page.results.iter().filter_map(|item| {
                let id = item.get("relation")?.get("id")?.as_str()?;
                Some(id.to_string())
            }));
            if !page.has_more {
                return Ok(ids);
            }
            cursor = Some(next_cursor(&mut seen, page.next_cursor)?);
        }
        Err(ImportError::Network(format!(
            "the relation has more than {} entries",
            MAX_RELATION_PAGES * 100
        )))
    }
}

/// A property id as a URL path segment. Notion sends ids that are already
/// percent-encoded (`Y%3Ecd`), so a valid escape is kept.
fn encode_property_id(id: &str) -> String {
    let bytes = id.as_bytes();
    let mut out = String::with_capacity(id.len());
    for (i, &b) in bytes.iter().enumerate() {
        let is_escape = b == b'%'
            && bytes
                .get(i + 1..i + 3)
                .is_some_and(|hex| hex.iter().all(u8::is_ascii_hexdigit));
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'~') || is_escape {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// One page of a list endpoint's answer.
pub(crate) struct ListPage {
    pub results: Vec<Json>,
    pub has_more: bool,
    pub next_cursor: Option<String>,
}

impl ListPage {
    pub fn from_response(response: &Json) -> Result<Self> {
        let empty = Vec::new();
        let results = response
            .get("results")
            .and_then(Value::as_array)
            .unwrap_or(&empty)
            .clone();
        Ok(Self {
            results,
            has_more: response
                .get("has_more")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            next_cursor: response
                .get("next_cursor")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    }
}

/// A block's type name, `None` for partial blocks the API may return.
pub fn block_type(block: &Json) -> Option<&str> {
    block.get("type").and_then(Value::as_str)
}

/// Retryable statuses: server trouble, timeouts, and rate limits.
fn is_retryable(status: u16, code: Option<&str>, message: &str) -> bool {
    if status >= 500 || status == 429 || status == 408 {
        return true;
    }
    if let Some(code) = code {
        if RETRYABLE_CODES.contains(&code) {
            return true;
        }
    }
    // Some rendering timeouts answer 400 but ask to be retried.
    message
        .to_ascii_lowercase()
        .contains("retry with exponential backoff")
}

/// `Retry-After` as seconds, when the header carries a positive number.
fn retry_after_seconds(response: &HttpResponse) -> Option<f64> {
    parse_retry_after(response.header("retry-after"))
}

/// A positive `Retry-After`, clamped to [`MAX_RETRY_AFTER_SECS`]. The
/// header is server-controlled: `inf` parses as f64 infinity (a panic in
/// `Duration::from_secs_f64`, and a frozen scheduler clock), and a huge
/// finite value would park the import indefinitely.
fn parse_retry_after(value: Option<&str>) -> Option<f64> {
    value
        .and_then(|v| v.trim().parse::<f64>().ok())
        // NaN fails `> 0.0`; infinity passes and clamps to the cap.
        .filter(|s| *s > 0.0)
        .map(|s| s.min(MAX_RETRY_AFTER_SECS))
}

/// The cursor for the next page of a list answer that said `has_more`.
/// The server is untrusted: a missing cursor would restart from page one
/// and a repeated one (or a cycle) would loop forever, growing `out`.
fn next_cursor(seen: &mut HashSet<String>, next: Option<String>) -> Result<String> {
    match next {
        Some(cursor) if !cursor.is_empty() && seen.insert(cursor.clone()) => Ok(cursor),
        _ => Err(ImportError::Network(
            "Notion API pagination did not advance (missing or repeated cursor)".into(),
        )),
    }
}

fn backoff_seconds(attempt: u32) -> f64 {
    2f64.powi(attempt as i32)
}

/// `(code, message)` out of an API error body, either possibly absent.
fn error_fields(response: &HttpResponse) -> (Option<String>, String) {
    match response.json() {
        Ok(value) => (
            value
                .get("code")
                .and_then(Value::as_str)
                .map(str::to_string),
            value
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ),
        Err(_) => (None, String::new()),
    }
}

/// Notion storage answers 202 while preparing a file; external servers may
/// use 202 as a refusal.
fn worth_another_try(status: u16, notion_hosted: bool) -> bool {
    if status == 202 {
        return notion_hosted;
    }
    matches!(status, 408 | 425 | 429 | 500 | 502 | 503 | 504)
}
