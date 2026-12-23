//! MockTransport-driven tests for the Notion API importer: request
//! shapes (auth + version headers), pagination, throttle retry, block
//! conversions per type, property frontmatter, attachment writing,
//! database import with `.base` files, and child-page wiki links.
//!
//! Scenarios mirror the reference tests in `tests/fixtures/notion-api/`
//! (example-page, example-search, example-database, retry, board-views).

use super::*;
use crate::context::ImportContext;
use crate::formats::base::ImporterBase;
use crate::http::{HttpRequest, HttpResponse, HttpTransport, MockTransport};
use crate::options::{DuplicateHandling, ImportOptions};
use crate::time::FileTimes;
use crate::vault::MemoryVaultWriter;
use serde_json::{json, Value as Json};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Test scaffolding
// ---------------------------------------------------------------------------

/// A routing mock: requests are recorded, and each one is answered by the
/// routes (404-not-found when no route matches, like an unknown object).
struct Router {
    requests: Mutex<Vec<HttpRequest>>,
    #[allow(clippy::type_complexity)] // the routing closure is the mock's whole shape
    routes: Box<dyn Fn(&HttpRequest) -> Option<HttpResponse> + Send + Sync>,
}

impl Router {
    fn new(routes: impl Fn(&HttpRequest) -> Option<HttpResponse> + Send + Sync + 'static) -> Self {
        Self {
            requests: Mutex::new(Vec::new()),
            routes: Box::new(routes),
        }
    }
}

impl HttpTransport for Router {
    fn request(&self, request: HttpRequest) -> crate::error::Result<HttpResponse> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request.clone());
        if let Some(response) = (self.routes)(&request) {
            return Ok(response);
        }
        Ok(json_response(
            404,
            json!({
                "object": "error",
                "status": 404,
                "code": "object_not_found",
                "message": format!("no route for {}", request.url)
            }),
        ))
    }
}

fn json_response(status: u16, value: Json) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(&value).expect("json serializes"),
    }
}

fn ok_json(value: Json) -> HttpResponse {
    json_response(200, value)
}

fn error_response(status: u16, code: &str, message: &str) -> HttpResponse {
    json_response(
        status,
        json!({
            "object": "error",
            "status": status,
            "code": code,
            "message": message
        }),
    )
}

/// A list endpoint's page.
fn list_page(results: Vec<Json>, has_more: bool, next_cursor: Option<&str>) -> Json {
    json!({
        "object": "list",
        "results": results,
        "has_more": has_more,
        "next_cursor": next_cursor
    })
}

fn rich(content: &str) -> Json {
    json!({
        "type": "text",
        "text": { "content": content },
        "plain_text": content,
        "annotations": { "bold": false, "italic": false, "strikethrough": false, "underline": false, "code": false, "color": "default" },
        "href": null
    })
}

fn block(id: &str, block_type: &str, payload: Json) -> Json {
    let mut b = json!({
        "object": "block",
        "id": id,
        "type": block_type,
        "has_children": false,
        "archived": false
    });
    b[block_type] = payload;
    b
}

fn with_children(mut block: Json) -> Json {
    block["has_children"] = json!(true);
    block
}

fn title_prop(content: &str) -> Json {
    json!({ "type": "title", "title": [
        { "type": "text", "text": { "content": content }, "plain_text": content }
    ] })
}

fn workspace_page(id: &str, title: &str) -> Json {
    json!({
        "object": "page",
        "id": id,
        "parent": { "type": "workspace", "workspace": true },
        "created_time": "2024-01-05T09:00:00.000Z",
        "last_edited_time": "2024-06-01T12:30:00.000Z",
        "properties": { "title": title_prop(title) }
    })
}

fn base_options() -> ImportOptions {
    ImportOptions {
        output_folder: "Notion".into(),
        ..Default::default()
    }
}

fn notion_options(token: &str) -> ImportOptions {
    let mut opts = base_options();
    opts.format_options
        .insert("notion-api".into(), json!({ "token": token }));
    opts
}

/// Time hooks: sleeps are recorded, never waited; the clock advances with
/// each sleep so the scheduler cannot spin on a frozen instant.
fn time_hooks() -> (Arc<Mutex<Vec<f64>>>, Arc<Mutex<f64>>) {
    (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(0.0)))
}

fn client_with_time<'a>(
    transport: &'a dyn HttpTransport,
    waits: &Arc<Mutex<Vec<f64>>>,
    clock: &Arc<Mutex<f64>>,
) -> NotionClient<'a> {
    let waits_for_sleep = waits.clone();
    let clock_for_sleep = clock.clone();
    let sleep: client::SleepFn = Arc::new(move |seconds| {
        waits_for_sleep
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(seconds);
        *clock_for_sleep
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) += seconds;
    });
    let clock_for_now = clock.clone();
    let now: client::NowFn = Arc::new(move || {
        *clock_for_now
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    });
    NotionClient::with_time(transport, "secret-token", sleep, now)
}

/// Build a conversion context in the caller's frame (the context borrows
/// the run and the mention sink, so they must outlive it here).
macro_rules! make_ctx {
    ($client:expr, $ctx:expr, $vault:expr, mut $cc:ident) => {
        let base = ImporterBase::new(FormatId::NotionApi, &base_options());
        let run = Run::new(
            NotionOptions::from_format_options(&base_options()),
            "Notion".into(),
        );
        let mentions = RefCell::new(blocks::Mentions::new());
        let mut $cc = blocks::ConvCtx {
            run: &run,
            client: $client,
            ctx: $ctx,
            vault: $vault,
            base: &base,
            folder: "Notion".into(),
            file: "Notion/Example.md".into(),
            page_title: "Example".into(),
            download_external: false,
            single_line_breaks: false,
            indent: 0,
            for_children_only: false,
            in_synced_block: false,
            mentions: &mentions,
        };
    };
    ($client:expr, $ctx:expr, $vault:expr, $cc:ident) => {
        let base = ImporterBase::new(FormatId::NotionApi, &base_options());
        let run = Run::new(
            NotionOptions::from_format_options(&base_options()),
            "Notion".into(),
        );
        let mentions = RefCell::new(blocks::Mentions::new());
        let $cc = blocks::ConvCtx {
            run: &run,
            client: $client,
            ctx: $ctx,
            vault: $vault,
            base: &base,
            folder: "Notion".into(),
            file: "Notion/Example.md".into(),
            page_title: "Example".into(),
            download_external: false,
            single_line_breaks: false,
            indent: 0,
            for_children_only: false,
            in_synced_block: false,
            mentions: &mentions,
        };
    };
}

/// The URL path after the API root.
fn path_of(request: &HttpRequest) -> &str {
    let path = request.url.split("/v1/").nth(1).unwrap_or("");
    // Routers match on the path only; pagination tests read the raw URL.
    path.split('?').next().unwrap_or("")
}

// ---------------------------------------------------------------------------
// Request shapes: headers, retries, throttling, pagination
// ---------------------------------------------------------------------------

#[test]
fn requests_carry_auth_and_version_headers() {
    let router = Router::new(|req| {
        if req.url.ends_with("/search") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let client = NotionClient::new(&router, "secret-token");
    let ctx = ImportContext::new();
    client
        .post(&ctx, "/search", &json!({ "page_size": 100 }))
        .unwrap();

    let requests = router.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.header("Authorization"), Some("Bearer secret-token"));
    assert_eq!(
        request.header("Notion-Version"),
        Some(client::NOTION_VERSION)
    );
    assert_eq!(client::NOTION_VERSION, "2025-09-03");
    assert!(request.url.starts_with("https://api.notion.com/v1/"));
}

#[test]
fn transient_statuses_are_retried_then_success() {
    for (status, code) in [
        (429u16, "rate_limited"),
        (408, "request_timeout"),
        (500, "internal_server_error"),
        (502, "bad_gateway"),
        (503, "service_unavailable"),
        (504, "gateway_timeout"),
    ] {
        let calls = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&calls);
        let transport = MockTransport::new(move |_req| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            if *count == 1 {
                Ok(error_response(status, code, "transient"))
            } else {
                Ok(ok_json(list_page(vec![], false, None)))
            }
        });
        let (waits, clock) = time_hooks();
        let client = client_with_time(&transport, &waits, &clock);
        let ctx = ImportContext::new();
        let result = client.post(&ctx, "/search", &json!({}));
        assert!(result.is_ok(), "{status} should retry");
        assert_eq!(*calls.lock().unwrap(), 2, "{status} retried once");
        assert_eq!(waits.lock().unwrap().len(), 1, "{status} backed off once");
    }
}

#[test]
fn retry_after_header_is_honored_over_the_backoff_guess() {
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count == 1 {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), "7".into())],
                body: serde_json::to_vec(&json!({
                    "object": "error", "status": 429,
                    "code": "rate_limited", "message": "Slow down"
                }))
                .expect("json"),
            })
        } else {
            Ok(ok_json(json!({ "ok": true })))
        }
    });
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    client.get(&ctx, "/pages/p1").unwrap();
    let waits = waits.lock().unwrap();
    assert_eq!(
        waits.first().copied(),
        Some(7.0),
        "the asked delay is waited"
    );
    assert!(
        waits.len() <= 3,
        "the rate limiter refills promptly after: {waits:?}"
    );
}

#[test]
fn permanent_errors_fail_immediately() {
    for (status, code) in [
        (401u16, "unauthorized"),
        (403, "restricted_resource"),
        (404, "object_not_found"),
        (400, "validation_error"),
    ] {
        let calls = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&calls);
        let transport = MockTransport::new(move |_req| {
            *counter.lock().unwrap() += 1;
            Ok(error_response(status, code, "permanent"))
        });
        let client = NotionClient::new(&transport, "t");
        let ctx = ImportContext::new();
        let result = client.get(&ctx, "/pages/p1");
        assert!(result.is_err(), "{code} must not retry");
        assert_eq!(*calls.lock().unwrap(), 1, "{code} asked once");
    }
}

#[test]
fn rate_limit_gives_up_after_bounded_retries() {
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        *counter.lock().unwrap() += 1;
        Ok(error_response(429, "rate_limited", "Slow down"))
    });
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let error = client.get(&ctx, "/pages/p1").unwrap_err();
    assert_eq!(*calls.lock().unwrap(), client::MAX_RETRIES as usize + 1);
    let message = error.to_string();
    assert!(
        message.contains("rate limited"),
        "exhaustion says so: {message}"
    );
    assert_eq!(waits.lock().unwrap().len(), client::MAX_RETRIES as usize);
}

#[test]
fn a_400_that_asks_for_backoff_is_retried() {
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count == 1 {
            Ok(error_response(
                400,
                "validation_error",
                "Public API object rendering exceeded the response time budget. \
                 Retry with exponential backoff; if the issue persists, reduce the size of the request.",
            ))
        } else {
            Ok(ok_json(json!({ "ok": true })))
        }
    });
    let client = NotionClient::new(&transport, "t");
    let ctx = ImportContext::new();
    assert!(client.get(&ctx, "/blocks/b/children").is_ok());
    assert_eq!(*calls.lock().unwrap(), 2);
}

#[test]
fn cancellation_during_backoff_stops_the_retry() {
    let calls = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        *counter.lock().unwrap() += 1;
        Ok(error_response(429, "rate_limited", "Slow down"))
    });
    let client = NotionClient::new(&transport, "t");
    let ctx = ImportContext::new();
    ctx.cancel();
    let result = client.get(&ctx, "/pages/p1");
    assert!(result.is_err());
    assert_eq!(*calls.lock().unwrap(), 1, "no retry after cancellation");
}

#[test]
fn search_and_block_children_paginate() {
    let ctx = ImportContext::new();

    let pages: Mutex<u32> = Mutex::new(0);
    let transport = MockTransport::new(move |_req| {
        let mut page = pages.lock().unwrap();
        *page += 1;
        if *page == 1 {
            Ok(ok_json(list_page(
                vec![workspace_page("p1", "One")],
                true,
                Some("cursor-2"),
            )))
        } else {
            Ok(ok_json(list_page(
                vec![workspace_page("p2", "Two")],
                false,
                None,
            )))
        }
    });
    let client = NotionClient::new(&transport, "t");
    let mut results = Vec::new();
    client.search_all(&ctx, &mut results).unwrap();
    assert_eq!(results.len(), 2);

    // Block children send the cursor back as a query parameter.
    let calls: Arc<Mutex<u32>> = Arc::new(Mutex::new(0));
    let page_counter = Arc::clone(&calls);
    let seen_cursors: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let cursor_sink = Arc::clone(&seen_cursors);
    let transport = MockTransport::new(move |req| {
        if req.url.contains("/blocks/page-1/children") {
            let cursor = req
                .url
                .split("start_cursor=")
                .nth(1)
                .unwrap_or("")
                .to_string();
            cursor_sink.lock().unwrap().push(cursor);
            let mut page = page_counter.lock().unwrap();
            *page += 1;
            if *page == 1 {
                Ok(ok_json(list_page(
                    vec![block(
                        "b1",
                        "paragraph",
                        json!({ "rich_text": [rich("one")] }),
                    )],
                    true,
                    Some("next-cursor"),
                )))
            } else {
                Ok(ok_json(list_page(
                    vec![block(
                        "b2",
                        "paragraph",
                        json!({ "rich_text": [rich("two")] }),
                    )],
                    false,
                    None,
                )))
            }
        } else {
            Ok(ok_json(list_page(vec![], false, None)))
        }
    });
    let client = NotionClient::new(&transport, "t");
    let mut blocks = Vec::new();
    client
        .block_children_all(&ctx, "page-1", &mut blocks)
        .unwrap();
    assert_eq!(blocks.len(), 2);
    assert_eq!(
        *seen_cursors.lock().unwrap(),
        vec![String::new(), "next-cursor".to_string()]
    );
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn discovery_imports_top_level_items_only() {
    // tests/fixtures/notion-api/example-search.json: every object/parent
    // combination observed in a real workspace.
    let fixture: Json = serde_json::from_str(include_str!(
        "../../../tests/fixtures/notion-api/example-search.json"
    ))
    .expect("fixture parses");
    let results = fixture["results"].as_array().cloned().unwrap_or_default();

    // Pages answer from the fixture itself; data sources answer with the
    // rows the fixture carries for them.
    let mut pages_by_id: HashMap<String, Json> = HashMap::new();
    let mut rows_by_source: HashMap<String, Vec<Json>> = HashMap::new();
    for item in &results {
        let id = item["id"].as_str().unwrap_or_default().to_string();
        match item["object"].as_str() {
            Some("page") => {
                pages_by_id.insert(id.clone(), item.clone());
                if item["parent"]["type"] == json!("data_source_id") {
                    let source = item["parent"]["data_source_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string();
                    rows_by_source.entry(source).or_default().push(item.clone());
                }
            }
            Some("data_source") => {
                let name = item["title"][0]["plain_text"]
                    .as_str()
                    .unwrap_or("Untitled Database")
                    .to_string();
                pages_by_id.insert(
                    id.clone(),
                    json!({
                        "object": "data_source",
                        "id": id,
                        "name": name,
                        "title": [ { "type": "text", "plain_text": name } ],
                        "parent": { "type": "database_id", "database_id": id }
                    }),
                );
            }
            _ => {}
        }
    }

    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(results.clone(), false, None)));
        }
        if let Some(id) = path.strip_prefix("databases/") {
            let id = id.split('?').next().unwrap_or("");
            if let Some(source) = pages_by_id.get(id) {
                return Some(ok_json(json!({
                    "object": "database",
                    "id": id,
                    "title": source["title"].clone(),
                    "data_sources": [ { "id": id } ]
                })));
            }
            return None;
        }
        if let Some(id) = path.strip_prefix("data_sources/") {
            let id = id
                .split('?')
                .next()
                .unwrap_or("")
                .split("/query")
                .next()
                .unwrap_or("");
            if let Some(source) = pages_by_id.get(id) {
                if path.ends_with("/query") {
                    let rows = rows_by_source.get(id).cloned().unwrap_or_default();
                    return Some(ok_json(list_page(rows, false, None)));
                }
                return Some(ok_json(source.clone()));
            }
            return None;
        }
        if let Some(rest) = path.strip_prefix("pages/") {
            let id = rest.split('?').next().unwrap_or("");
            if let Some(page) = pages_by_id.get(id) {
                return Some(ok_json(page.clone()));
            }
            return None;
        }
        if path.starts_with("blocks/") && path.contains("/children") {
            let block_id = path
                .strip_prefix("blocks/")
                .and_then(|rest| rest.split('/').next())
                .unwrap_or("");
            // "Getting started" hosts the nested Tasks database.
            if block_id == "10000000-0000-4000-8000-000000000001" {
                return Some(ok_json(list_page(
                    vec![block(
                        "20000000-0000-4000-8000-000000000002",
                        "child_database",
                        json!({ "title": "Tasks" }),
                    )],
                    false,
                    None,
                )));
            }
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let names: Vec<String> = vault
        .snapshot()
        .iter()
        .map(|(path, _)| path.to_string())
        .collect();
    // Top-level pages import; nested pages arrive only through parents.
    assert!(
        names.iter().any(|n| n.contains("Getting started")),
        "{names:?}"
    );
    assert!(names.iter().any(|n| n.contains("An orphan")), "{names:?}");
    assert!(
        !names.iter().any(|n| n.contains("A nested page")),
        "{names:?}"
    );
    // Inline databases (block-parented) are dropped with their rows.
    assert!(
        !names.iter().any(|n| n.contains("inline database")),
        "{names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.contains("A row of the inline database")),
        "{names:?}"
    );
    // Workspace-level data sources import with their rows.
    assert!(
        names
            .iter()
            .any(|n| n.contains("Reading list/The Long Way.md")),
        "{names:?}"
    );
    assert!(
        names
            .iter()
            .any(|n| n.contains("Tasks/Water the plants.md")),
        "{names:?}"
    );
}

#[test]
fn missing_token_is_a_configuration_error() {
    let transport = MockTransport::always_json(200, json!({}));
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = base_options();
    let error = run_import(&ctx, &transport, &opts, &vault).unwrap_err();
    assert!(error.to_string().contains("token"), "{error}");
    assert_eq!(vault.file_count(), 0);
}

#[test]
fn empty_workspace_reports_and_writes_nothing() {
    let transport = MockTransport::always_json(200, list_page(vec![], false, None));
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &transport, &opts, &vault).unwrap();
    assert_eq!(vault.file_count(), 0);
    assert!(ctx
        .log()
        .iter()
        .any(|entry| entry.name.contains("No pages or databases")));
}

#[test]
fn a_root_page_id_imports_just_that_item() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![
                    workspace_page("keep", "Keep me"),
                    workspace_page("skip", "Skip me"),
                ],
                false,
                None,
            )));
        }
        if path == "pages/keep" {
            return Some(ok_json(workspace_page("keep", "Keep me")));
        }
        if path == "pages/skip" {
            return Some(ok_json(workspace_page("skip", "Skip me")));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let mut opts = notion_options("t");
    opts.format_options.insert(
        "notion-api".into(),
        json!({ "token": "t", "root_page_id": "keep" }),
    );
    run_import(&ctx, &router, &opts, &vault).unwrap();
    assert!(vault.exists("Notion/Keep me.md"));
    assert!(!vault.exists("Notion/Skip me.md"));
}

// ---------------------------------------------------------------------------
// Block conversion (the example-page fixture scenario)
// ---------------------------------------------------------------------------

/// The example-page fixture, served as HTTP: every block type the
/// converter handles, with the nested children fixtures.
fn example_page_router() -> Router {
    let fixture: Json = serde_json::from_str(include_str!(
        "../../../tests/fixtures/notion-api/example-page.json"
    ))
    .expect("fixture parses");
    let page_id = fixture["pageId"].as_str().unwrap().to_string();
    let blocks_by_id = fixture["blocks"].clone();
    Router::new(move |req| {
        let path = path_of(req);
        if let Some(rest) = path.strip_prefix("blocks/") {
            let id = rest
                .split('/')
                .next()
                .unwrap_or("")
                .split('?')
                .next()
                .unwrap_or("");
            if let Some(entry) = blocks_by_id.get(id) {
                return Some(ok_json(entry.clone()));
            }
            return Some(ok_json(list_page(vec![], false, None)));
        }
        if path == format!("pages/{page_id}").as_str() {
            return Some(ok_json(json!({
                "object": "page", "id": page_id,
                "parent": { "type": "workspace", "workspace": true },
                "properties": { "title": title_prop("Example page") }
            })));
        }
        None
    })
}

#[test]
fn converts_the_example_page_fixture() {
    let transport = example_page_router();
    let client = NotionClient::new(&transport, "t");
    let ctx = ImportContext::new();
    let page_id = "10000000-0000-4000-8000-000000000001";
    let mut blocks = Vec::new();
    client
        .block_children_all(&ctx, page_id, &mut blocks)
        .unwrap();

    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let counters = RefCell::new(HashMap::new());
    let markdown = blocks::convert_blocks(&blocks, &cc, &mut counters.borrow_mut());

    let expected = "\
# A heading

Plain, **bold**, *italic*, ~~struck~~, <u>underlined</u>, `code`, ==highlighted== and a [link](https://example.com).

## Lists

- First
    - Nested
1. Step one
2. Step two
- [x] Done
- [ ] Not done

> A quoted line.

> [!tip] 💡
> Something to note.

```javascript
const answer = 42;
console.log(answer);
```

---

> [!note]+ More detail
> Hidden until opened.

$$
E = mc^2
$$

| Name | Value |
| --- | --- |
| Answer | 42 |

[https://example.com/reading](https://example.com/reading)

A date mention:  2024-06-01 

## Indented text

A parent line.
    An indented child line.

    An indented line under an empty parent.";
    assert_eq!(markdown, expected, "full conversion:\n{markdown}");
}

#[test]
fn single_line_breaks_mode_compacts_the_note() {
    let transport = example_page_router();
    let client = NotionClient::new(&transport, "t");
    let ctx = ImportContext::new();
    let mut blocks = Vec::new();
    client
        .block_children_all(&ctx, "10000000-0000-4000-8000-000000000001", &mut blocks)
        .unwrap();

    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, mut cc);
    cc.single_line_breaks = true;
    let counters = RefCell::new(HashMap::new());
    let tight = blocks::convert_blocks(&blocks, &cc, &mut counters.borrow_mut());
    assert!(
        tight.contains("## Lists\n- First"),
        "list items stay compact:\n{tight}"
    );
    assert!(
        tight.contains("```\n\n---"),
        "divider keeps its spacing before:\n{tight}"
    );
    assert!(!tight.contains("\n\n\n"), "never three newlines:\n{tight}");
}

// ---------------------------------------------------------------------------
// Full page import: frontmatter, child pages, attachments
// ---------------------------------------------------------------------------

#[test]
fn imports_page_with_frontmatter_properties_and_child_page() {
    let child_blocks = list_page(
        vec![block(
            "cp-para",
            "paragraph",
            json!({ "rich_text": [rich("Child content")] }),
        )],
        false,
        None,
    );
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Root page")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(json!({
                "object": "page",
                "id": "p1",
                "parent": { "type": "workspace", "workspace": true },
                "created_time": "2024-01-05T09:00:00.000Z",
                "last_edited_time": "2024-06-01T12:30:00.000Z",
                "cover": { "type": "external", "external": { "url": "https://img.example/cover.png" } },
                "properties": {
                    "title": title_prop("Root page"),
                    "Status": { "type": "select", "select": { "id": "s1", "name": "In progress", "color": "blue" } },
                    "Tags": { "type": "multi_select", "multi_select": [
                        { "id": "t1", "name": "Home", "color": "blue" },
                        { "id": "t2", "name": "Work", "color": "red" }
                    ] },
                    "Done": { "type": "checkbox", "checkbox": true },
                    "Priority": { "type": "number", "number": 3 },
                    "When": { "type": "date", "date": { "start": "2024-06-01", "end": null } },
                    "Range": { "type": "date", "date": { "start": "2024-06-01", "end": "2024-06-05" } },
                    "Notes": { "type": "rich_text", "rich_text": [rich("Some notes")] },
                    "Link": { "type": "url", "url": "https://example.com" }
                }
            })));
        }
        if path == "pages/child-1" {
            return Some(ok_json(json!({
                "object": "page",
                "id": "child-1",
                "parent": { "type": "page_id", "page_id": "p1" },
                "created_time": "2024-02-05T09:00:00.000Z",
                "last_edited_time": "2024-06-02T12:30:00.000Z",
                "properties": { "title": title_prop("Child page") }
            })));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![
                    block(
                        "intro",
                        "paragraph",
                        json!({ "rich_text": [rich("Intro")] }),
                    ),
                    block("child-1", "child_page", json!({ "title": "Child page" })),
                ],
                false,
                None,
            )));
        }
        if path == "blocks/child-1/children" {
            return Some(ok_json(child_blocks.clone()));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let root = String::from_utf8_lossy(&vault.read_file("Notion/Root page/Root page.md").unwrap())
        .into_owned();
    assert!(root.contains("notion-id: p1"), "{root}");
    assert!(root.contains("Status: In progress"), "{root}");
    assert!(root.contains("- Home"), "{root}");
    assert!(root.contains("- Work"), "{root}");
    assert!(root.contains("Done: true"), "{root}");
    assert!(root.contains("Priority: 3"), "{root}");
    assert!(root.contains("When: 2024-06-01"), "{root}");
    assert!(root.contains("Range: 2024-06-01 to 2024-06-05"), "{root}");
    assert!(root.contains("Notes: Some notes"), "{root}");
    assert!(root.contains("Link: https://example.com"), "{root}");
    assert!(root.contains("Intro"), "{root}");
    // The child imports under the parent page's folder and links back.
    assert!(root.contains("[[Notion/Root page/Child page]]"), "{root}");
    // External cover URLs stay links unless downloads are enabled.
    assert!(
        root.contains("cover: https://img.example/cover.png"),
        "{root}"
    );

    let child =
        String::from_utf8_lossy(&vault.read_file("Notion/Root page/Child page.md").unwrap())
            .into_owned();
    assert!(child.contains("notion-id: child-1"), "{child}");
    assert!(child.contains("Child content"), "{child}");
}

#[test]
fn hosted_attachments_download_through_the_transport() {
    let downloads = Arc::new(Mutex::new(0));
    let download_counter = Arc::clone(&downloads);
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Media page")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Media page")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![
                    block(
                        "img1",
                        "image",
                        json!({
                            "type": "file",
                            "file": { "url": "https://filestore.notion-static.com/img.png" },
                            "caption": [{ "type": "text", "plain_text": "A picture" }]
                        }),
                    ),
                    block(
                        "doc1",
                        "file",
                        json!({
                            "type": "file",
                            "file": { "url": "https://filestore.notion-static.com/doc.pdf" },
                            "caption": []
                        }),
                    ),
                ],
                false,
                None,
            )));
        }
        if req.url.contains("notion-static.com/img.png") {
            *download_counter.lock().unwrap() += 1;
            return Some(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "image/png".into())],
                body: vec![0x89, b'P', b'N', b'G'],
            });
        }
        if req.url.contains("notion-static.com/doc.pdf") {
            *download_counter.lock().unwrap() += 1;
            return Some(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "application/pdf".into())],
                body: b"%PDF-1.4".to_vec(),
            });
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    assert_eq!(*downloads.lock().unwrap(), 2, "both hosted files fetched");
    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Media page.md").unwrap()).into_owned();
    assert!(note.contains("![[Notion/img.png|A picture]]"), "{note}");
    assert!(note.contains("[[Notion/doc.pdf]]"), "{note}");
    assert_eq!(
        vault.read_file("Notion/img.png").unwrap(),
        vec![0x89, b'P', b'N', b'G']
    );
    assert_eq!(
        vault.read_file("Notion/doc.pdf").unwrap(),
        b"%PDF-1.4".to_vec()
    );
    assert_eq!(ctx.stats().attachments, 2);
}

#[test]
fn external_attachments_stay_links_unless_asked() {
    let router = Router::new(|req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Ext page")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Ext page")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "ext1",
                    "image",
                    json!({ "type": "external", "external": { "url": "https://cdn.example/cat.jpg" } }),
                )],
                false,
                None,
            )));
        }
        if req.url.contains("cdn.example/cat.jpg") {
            return Some(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "image/jpeg".into())],
                body: vec![0xFF, 0xD8, 0xFF],
            });
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    // Default: no external downloads.
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();
    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Ext page.md").unwrap()).into_owned();
    assert!(
        note.contains("![](https://cdn.example/cat.jpg)"),
        "embeds keep the ! prefix: {note}"
    );

    // Asked: the file lands locally, extension inferred from the type.
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let mut opts = notion_options("t");
    opts.format_options.insert(
        "notion-api".into(),
        json!({ "token": "t", "download_external_attachments": true }),
    );
    run_import(&ctx, &router, &opts, &vault).unwrap();
    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Ext page.md").unwrap()).into_owned();
    assert!(note.contains("![[Notion/cat.jpg]]"), "{note}");
    assert!(vault.exists("Notion/cat.jpg"));
}

#[test]
fn hosted_attachment_retries_on_transient_statuses() {
    let attempts = Arc::new(Mutex::new(0));
    let attempt_counter = Arc::clone(&attempts);
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Retry media")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Retry media")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "img1",
                    "image",
                    json!({ "type": "file", "file": { "url": "https://filestore.notion-static.com/a.png" } }),
                )],
                false,
                None,
            )));
        }
        if req.url.contains("notion-static.com/a.png") {
            let mut count = attempt_counter.lock().unwrap();
            *count += 1;
            if *count <= 2 {
                // Notion storage answers 202 while preparing the file.
                return Some(HttpResponse {
                    status: 202,
                    headers: vec![],
                    body: vec![],
                });
            }
            return Some(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "image/png".into())],
                body: vec![1, 2, 3],
            });
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let (waits, clock) = time_hooks();
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    let base = ImporterBase::new(FormatId::NotionApi, &opts);
    let output_root = base
        .resolve_output_folder(&vault, DEFAULT_OUTPUT_FOLDER)
        .unwrap();
    let client = client_with_time(&router, &waits, &clock);
    let run = Run::new(
        NotionOptions::from_format_options(&opts),
        output_root.clone(),
    );
    let params = FetchParams {
        page_id: "p1",
        parent_path: &output_root,
        database_tag: None,
        custom_file_name: None,
        page: None,
        blocks: None,
    };
    fetch_and_import_page(&run, &client, &ctx, &vault, &base, &params).unwrap();
    assert_eq!(*attempts.lock().unwrap(), 3, "202 twice, then success");
    assert!(
        waits.lock().unwrap().len() >= 2,
        "backed off between attempts"
    );
    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Retry media.md").unwrap()).into_owned();
    assert!(note.contains("![[Notion/a.png]]"), "{note}");
}

// ---------------------------------------------------------------------------
// Databases: query, `.base` file, relations, row notes
// ---------------------------------------------------------------------------

const DS_ID: &str = "11111111-1111-1111-1111-111111111111";
const DB_ID: &str = "22222222-2222-2222-2222-222222222222";

fn movie_row(id: &str, title: &str, year: i64) -> Json {
    json!({
        "object": "page",
        "id": id,
        "created_time": "2024-01-05T09:00:00.000Z",
        "last_edited_time": "2024-06-01T12:30:00.000Z",
        "parent": { "type": "data_source_id", "data_source_id": DS_ID },
        "properties": {
            "Title": title_prop(title),
            "Year": { "id": "Y%3Ecd", "type": "number", "number": year }
        }
    })
}

fn movies_search_item() -> Json {
    json!({
        "object": "data_source",
        "id": DS_ID,
        "database_parent": { "type": "workspace", "workspace": true },
        "name": "Movies",
        "title": [{ "type": "text", "text": { "content": "Movies" }, "plain_text": "Movies" }]
    })
}

#[test]
fn imports_database_with_base_file_and_row_notes() {
    let data_source = json!({
        "object": "data_source",
        "id": DS_ID,
        "name": "Movies",
        "parent": { "type": "database_id", "database_id": DB_ID },
        "properties": {
            "Title": { "id": "title", "name": "Title", "type": "title", "title": {} },
            "Year": { "id": "Y%3Ecd", "name": "Year", "type": "number", "number": {} },
            "Director": { "id": "dEf2", "name": "Director", "type": "relation", "relation": {
                "database_id": "99999999-9999-9999-9999-999999999999",
                "type": "dual_property", "dual_property": { "synced_property_name": "Films" }
            } }
        }
    });
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(vec![movies_search_item()], false, None)));
        }
        if path.starts_with("data_sources/11111111") && path.ends_with("/query") {
            let mut row = movie_row("row-1", "The Long Way", 2019);
            row["properties"]["Director"] = json!({ "id": "dEf2", "type": "relation",
                "relation": [{ "id": "person-1" }] });
            return Some(ok_json(list_page(
                vec![row, movie_row("row-2", "The Long Way Back", 2023)],
                false,
                None,
            )));
        }
        if path.starts_with("data_sources/11111111") {
            return Some(ok_json(data_source.clone()));
        }
        if path == "pages/person-1" {
            return Some(ok_json(json!({
                "object": "page", "id": "person-1",
                "properties": { "title": title_prop("Ada Lovelace") }
            })));
        }
        if path == "blocks/row-1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "scene",
                    "paragraph",
                    json!({ "rich_text": [rich("Opening scene")] }),
                )],
                false,
                None,
            )));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    // The `.base` view file selects rows by their backlink property.
    let base_file = String::from_utf8_lossy(&vault.read_file("Notion/Movies/Movies.base").unwrap())
        .into_owned();
    assert!(base_file.contains("# Movies"), "{base_file}");
    assert!(
        base_file.contains("note[\"base\"] == link(\"Movies.base\")"),
        "{base_file}"
    );
    assert!(base_file.contains("displayName: Title"), "{base_file}");
    assert!(base_file.contains("- file.name"), "{base_file}");
    assert!(base_file.contains("- Year"), "{base_file}");

    // Row notes carry frontmatter linking back to the `.base` file.
    let row = String::from_utf8_lossy(&vault.read_file("Notion/Movies/The Long Way.md").unwrap())
        .into_owned();
    assert!(row.contains("notion-id: row-1"), "{row}");
    assert!(row.contains("[[Movies.base]]"), "{row}");
    assert!(row.contains("Year: 2019"), "{row}");
    assert!(row.contains("Director:"), "{row}");
    assert!(row.contains("Opening scene"), "{row}");
    // Relations to pages outside the selection keep their titles.
    assert!(row.contains("Ada Lovelace"), "{row}");
    assert!(
        ctx.stats().notes >= 2,
        "both rows written: {:?}",
        ctx.stats()
    );
}

/// One `Movies` database with a single row.
fn movies_router() -> Router {
    Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(vec![movies_search_item()], false, None)));
        }
        if path.starts_with("data_sources/11111111") && path.ends_with("/query") {
            let row = movie_row("row-1", "The Long Way", 2019);
            return Some(ok_json(list_page(vec![row], false, None)));
        }
        if path.starts_with("data_sources/11111111") {
            return Some(ok_json(json!({
                "object": "data_source",
                "id": DS_ID,
                "name": "Movies",
                "parent": { "type": "database_id", "database_id": DB_ID },
                "properties": {
                    "Title": { "id": "title", "name": "Title", "type": "title", "title": {} }
                }
            })));
        }
        path.contains("/children")
            .then(|| ok_json(list_page(vec![], false, None)))
    })
}

/// Import `router` twice under `duplicates`, editing the view in between.
fn reimport_with_edited_view(duplicates: DuplicateHandling) -> MemoryVaultWriter {
    let vault = MemoryVaultWriter::new();
    let mut opts = notion_options("t");
    opts.duplicates = duplicates;
    let router = movies_router();
    run_import(&ImportContext::new(), &router, &opts, &vault).unwrap();
    vault
        .write_file(
            "Notion/Movies/Movies.base",
            b"my view",
            FileTimes::default(),
        )
        .unwrap();
    run_import(&ImportContext::new(), &router, &opts, &vault).unwrap();
    vault
}

#[test]
fn skip_mode_keeps_an_edited_database_view() {
    let vault = reimport_with_edited_view(DuplicateHandling::Skip);
    let view = vault.read_file("Notion/Movies/Movies.base").unwrap();
    assert_eq!(String::from_utf8_lossy(&view), "my view");
    assert!(!vault.exists("Notion/Movies/Movies 1.base"));
}

#[test]
fn skip_mode_applies_to_databases_that_only_relations_point_at() {
    const PEOPLE_DB: &str = "33333333-3333-3333-3333-333333333333";
    const PEOPLE_DS: &str = "44444444-4444-4444-4444-444444444444";
    let title = json!({ "id": "title", "name": "Title", "type": "title", "title": {} });
    let router = Router::new(move |req| {
        let path = path_of(req);
        let list = |items: Vec<Json>| Some(ok_json(list_page(items, false, None)));
        if path == "search" {
            return list(vec![movies_search_item()]);
        }
        if path.starts_with("databases/33333333") {
            return Some(ok_json(json!({
                "object": "database", "id": PEOPLE_DB,
                "title": [{ "plain_text": "People" }],
                "data_sources": [{ "id": PEOPLE_DS }]
            })));
        }
        let people = path.starts_with("data_sources/44444444");
        if !people && !path.starts_with("data_sources/11111111") {
            return path.contains("/children").then(|| list(vec![])).flatten();
        }
        if path.ends_with("/query") {
            if people {
                return list(vec![movie_row("person-1", "Ada", 1815)]);
            }
            let mut row = movie_row("row-1", "The Long Way", 2019);
            row["properties"]["Director"] = json!({ "id": "dir", "type": "relation",
                "relation": [{ "id": "person-1" }] });
            return list(vec![row]);
        }
        let (id, owner) = if people {
            (PEOPLE_DS, PEOPLE_DB)
        } else {
            (DS_ID, DB_ID)
        };
        let mut source = json!({
            "object": "data_source", "id": id, "name": "Movies",
            "parent": { "type": "database_id", "database_id": owner },
            "properties": { "Title": title.clone() }
        });
        if !people {
            source["properties"]["Director"] = json!({ "id": "dir", "name": "Director",
                "type": "relation", "relation": { "database_id": PEOPLE_DB } });
        }
        Some(ok_json(source))
    });
    let mut opts = notion_options("t");
    opts.duplicates = DuplicateHandling::Skip;
    opts.format_options.insert(
        "notion-api".into(),
        json!({ "token": "t", "import_linked_databases": true }),
    );
    let vault = MemoryVaultWriter::new();
    run_import(&ImportContext::new(), &router, &opts, &vault).unwrap();
    let view = "Notion/People/People.base";
    assert!(vault.exists(view), "the related database is imported");
    vault
        .write_file(view, b"my view", FileTimes::default())
        .unwrap();
    let before = vault.file_count();
    run_import(&ImportContext::new(), &router, &opts, &vault).unwrap();
    assert_eq!(vault.read_file(view).unwrap(), b"my view");
    assert_eq!(vault.file_count(), before, "no second copy of the rows");
}

#[test]
fn copy_mode_writes_a_fresh_database_view_that_its_rows_link_to() {
    let vault = reimport_with_edited_view(DuplicateHandling::CreateCopy);
    let read = |path: &str| String::from_utf8(vault.read_file(path).unwrap()).unwrap();
    assert_eq!(read("Notion/Movies/Movies.base"), "my view");
    let view = read("Notion/Movies/Movies 1.base");
    assert!(view.contains("link(\"Movies 1.base\")"), "{view}");
    let row = read("Notion/Movies/The Long Way 1.md");
    assert!(row.contains("[[Movies 1.base]]"), "{row}");
}

#[test]
fn relation_placeholders_are_rewritten_to_links_between_rows() {
    let data_source = json!({
        "object": "data_source",
        "id": DS_ID,
        "name": "Movies",
        "parent": { "type": "database_id", "database_id": DB_ID },
        "properties": {
            "Title": { "id": "title", "name": "Title", "type": "title", "title": {} },
            "Sequel": { "id": "seq", "name": "Sequel", "type": "relation", "relation": {
                "database_id": DS_ID, "type": "dual_property",
                "dual_property": { "synced_property_name": "Prequel" }
            } }
        }
    });
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(vec![movies_search_item()], false, None)));
        }
        if path.starts_with("data_sources/11111111") && path.ends_with("/query") {
            let mut row = movie_row("row-1", "The Long Way", 2019);
            row["properties"]["Sequel"] = json!({ "id": "seq", "type": "relation",
                "relation": [{ "id": "row-2" }] });
            return Some(ok_json(list_page(
                vec![row, movie_row("row-2", "The Long Way Back", 2023)],
                false,
                None,
            )));
        }
        if path.starts_with("data_sources/11111111") {
            return Some(ok_json(data_source.clone()));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let row = String::from_utf8_lossy(&vault.read_file("Notion/Movies/The Long Way.md").unwrap())
        .into_owned();
    assert!(
        row.contains("[[Notion/Movies/The Long Way Back|The Long Way Back]]"),
        "the relation became a link: {row}"
    );
    assert!(!row.contains("row-2"), "no raw ids remain: {row}");
}

#[test]
fn linked_databases_are_skipped_with_a_comment() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Has linked db")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Has linked db")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    DB_ID,
                    "child_database",
                    json!({ "title": "Untitled" }),
                )],
                false,
                None,
            )));
        }
        // The database has no data sources: a linked view.
        if path.starts_with("databases/22222222") {
            return Some(ok_json(json!({
                "object": "database", "id": DB_ID,
                "title": [{ "plain_text": "Linked" }],
                "data_sources": []
            })));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Has linked db.md").unwrap()).into_owned();
    assert!(
        note.contains("Linked database (not supported by the Notion API)"),
        "{note}"
    );
    assert!(
        !vault.exists("Notion/Linked"),
        "no folder for a linked view"
    );
}

#[test]
fn kanban_views_render_from_board_views() {
    // Mirror of tests/fixtures/notion-api/board-views.json (a slice).
    let views_list = list_page(
        vec![
            json!({ "object": "view", "id": "view-status" }),
            json!({ "object": "view", "id": "view-state" }),
        ],
        false,
        None,
    );
    let view_status = json!({
        "object": "view", "id": "view-status", "name": "Board", "type": "board",
        "data_source_id": DS_ID,
        "configuration": {
            "type": "board",
            "group_by": { "type": "status", "property_id": "stat", "sort": { "type": "manual" } },
            "properties": [
                { "property_id": "title", "visible": true },
                { "property_id": "prio", "visible": true },
                { "property_id": "tags", "visible": false }
            ],
            "cover": { "type": "page_cover" }
        }
    });
    let view_state = json!({
        "object": "view", "id": "view-state", "name": "By state", "type": "board",
        "data_source_id": DS_ID,
        "configuration": {
            "type": "board",
            "group_by": { "type": "formula", "property_id": "frml",
                "group_by": { "type": "text", "sort": { "type": "descending" } } }
        }
    });
    let schema = json!({
        "Name": { "id": "title", "name": "Name", "type": "title", "title": {} },
        "Status": { "id": "stat", "name": "Status", "type": "status", "status": {
            "options": [
                { "id": "s1", "name": "Not started", "color": "default" },
                { "id": "s2", "name": "In progress", "color": "blue" },
                { "id": "s3", "name": "Done", "color": "green" }
            ]
        } },
        "Priority": { "id": "prio", "name": "Priority", "type": "select", "select": {} },
        "Done": { "id": "done", "name": "Done", "type": "checkbox", "checkbox": {} },
        "State": { "id": "frml", "name": "State", "type": "formula",
            "formula": { "expression": "if(prop(\"Done\"), \"Closed\", \"Open\")" } }
    });
    let data_source = json!({
        "object": "data_source", "id": DS_ID, "name": "Tasks",
        "parent": { "type": "database_id", "database_id": DB_ID },
        "properties": schema
    });

    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![json!({
                    "object": "data_source", "id": DS_ID,
                    "database_parent": { "type": "workspace", "workspace": true },
                    "name": "Tasks"
                })],
                false,
                None,
            )));
        }
        if path.starts_with("data_sources/11111111") && path.ends_with("/query") {
            return Some(ok_json(list_page(
                vec![movie_row("row-a", "Paint the fence", 0)],
                false,
                None,
            )));
        }
        if path.starts_with("data_sources/11111111") {
            return Some(ok_json(data_source.clone()));
        }
        if path == "views" {
            return Some(ok_json(views_list.clone()));
        }
        if path == "views/view-status" {
            return Some(ok_json(view_status.clone()));
        }
        if path == "views/view-state" {
            return Some(ok_json(view_state.clone()));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });

    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let mut opts = notion_options("t");
    opts.format_options
        .insert("notion-api".into(), json!({ "token": "t", "kanban": true }));
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let base_file =
        String::from_utf8_lossy(&vault.read_file("Notion/Tasks/Tasks.base").unwrap()).into_owned();
    assert!(base_file.contains("type: kanban"), "{base_file}");
    assert!(base_file.contains("name: Board"), "{base_file}");
    assert!(base_file.contains("property: note.Status"), "{base_file}");
    assert!(base_file.contains("groupOrder"), "{base_file}");
    assert!(base_file.contains("- Not started"), "{base_file}");
    assert!(base_file.contains("image: note.cover"), "{base_file}");
    // The formula board converts and sorts descending.
    assert!(base_file.contains("property: formula.State"), "{base_file}");
    assert!(base_file.contains("direction: DESC"), "{base_file}");
    assert!(
        base_file.contains("if(note[\"Done\"], \"Closed\", \"Open\")"),
        "{base_file}"
    );
    // Hidden card columns stay out of the card order.
    let board_section = base_file.split("name: Board").nth(1).unwrap_or("");
    assert!(!board_section.contains("Tags"), "{board_section}");
}

// ---------------------------------------------------------------------------
// Formulas
// ---------------------------------------------------------------------------

#[test]
fn formula_results_are_stored_but_rollups_are_not() {
    let router = Router::new(|req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Formula page")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(json!({
                "object": "page", "id": "p1",
                "parent": { "type": "workspace", "workspace": true },
                "properties": {
                    "title": title_prop("Formula page"),
                    "Total": { "type": "formula", "formula": { "type": "number", "number": 42 } },
                    "Label": { "type": "formula", "formula": { "type": "string", "string": "done" } },
                    "Rollup": { "type": "rollup", "rollup": { "type": "number", "number": 7 } }
                }
            })));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();
    let note =
        String::from_utf8_lossy(&vault.read_file("Notion/Formula page.md").unwrap()).into_owned();
    assert!(note.contains("Total: 42"), "{note}");
    assert!(note.contains("Label: done"), "{note}");
    assert!(
        !note.contains("Rollup:"),
        "rollups are computed in the view: {note}"
    );
}

// ---------------------------------------------------------------------------
// Mention placeholders
// ---------------------------------------------------------------------------

#[test]
fn mentions_of_other_pages_become_links() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![
                    workspace_page("p1", "Mentioning page"),
                    workspace_page("p2", "Mentioned page"),
                ],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Mentioning page")));
        }
        if path == "pages/p2" {
            return Some(ok_json(workspace_page("p2", "Mentioned page")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "para",
                    "paragraph",
                    json!({ "rich_text": [
                rich("See "),
                { "type": "mention", "mention": { "type": "page", "page": { "id": "p2" } }, "plain_text": "Mentioned page" }
            ] }),
                )],
                false,
                None,
            )));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let note = String::from_utf8_lossy(&vault.read_file("Notion/Mentioning page.md").unwrap())
        .into_owned();
    assert!(note.contains("[[Notion/Mentioned page]]"), "{note}");
    assert!(!note.contains("NOTION_PAGE"), "{note}");
    // Without the source time the rewrite stamps "now", and a later Update
    // import takes the note for one edited in the vault.
    assert_eq!(
        vault.modified_ms("Notion/Mentioning page.md"),
        vault.modified_ms("Notion/Mentioned page.md"),
        "both pages share one source time; only the first was rewritten"
    );
}

// ---------------------------------------------------------------------------
// Synced blocks
// ---------------------------------------------------------------------------

#[test]
fn synced_blocks_write_one_shared_note_and_embed_it() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Sync host")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Sync host")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![
                    with_children(block(
                        "orig",
                        "synced_block",
                        json!({ "synced_from": null }),
                    )),
                    with_children(block(
                        "copy",
                        "synced_block",
                        json!({ "synced_from": { "block_id": "orig" } }),
                    )),
                ],
                false,
                None,
            )));
        }
        if path == "blocks/orig" {
            return Some(ok_json(with_children(block(
                "orig",
                "synced_block",
                json!({ "synced_from": null }),
            ))));
        }
        if path == "blocks/orig/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "orig-para",
                    "paragraph",
                    json!({ "rich_text": [rich("Shared content")] }),
                )],
                false,
                None,
            )));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();

    let shared = vault
        .snapshot()
        .into_iter()
        .find(|(path, _)| path.contains("synced block"))
        .expect("shared note written");
    let shared_text = String::from_utf8_lossy(&shared.1).into_owned();
    assert!(shared_text.contains("Shared content"), "{shared_text}");
    assert!(shared_text.contains("notion-id: orig"), "{shared_text}");

    let host =
        String::from_utf8_lossy(&vault.read_file("Notion/Sync host.md").unwrap()).into_owned();
    assert_eq!(
        host.matches("![[Notion/Sync host synced block]]").count(),
        2,
        "original and copy embed the same note: {host}"
    );
}

#[test]
fn a_second_synced_block_on_a_page_gets_its_placeholders_resolved() {
    // Both notes want the name "Sync host synced block", so the second one
    // is written under another name. The child databases have no route, so
    // each placeholder resolves to the "no access" text.
    let original = |id: &str| {
        let mut b = with_children(block(id, "synced_block", json!({ "synced_from": null })));
        b["last_edited_time"] = json!("2024-06-01T12:30:00.000Z");
        b
    };
    let router = Router::new(move |req| {
        let path = path_of(req);
        let list = |items: Vec<Json>| Some(ok_json(list_page(items, false, None)));
        let child = |id: &str| block(id, "child_database", json!({ "title": "Tasks" }));
        match path {
            "search" => list(vec![workspace_page("p1", "Sync host")]),
            "pages/p1" => Some(ok_json(workspace_page("p1", "Sync host"))),
            "blocks/p1/children" => list(vec![original("orig1"), original("orig2")]),
            "blocks/orig1" => Some(ok_json(original("orig1"))),
            "blocks/orig2" => Some(ok_json(original("orig2"))),
            "blocks/orig1/children" => list(vec![child(DS_ID)]),
            "blocks/orig2/children" => list(vec![child(DB_ID)]),
            _ => None,
        }
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    run_import(&ctx, &router, &notion_options("t"), &vault).unwrap();

    let synced: Vec<_> = vault
        .snapshot()
        .into_iter()
        .filter(|(path, _)| path.contains("synced block"))
        .collect();
    assert_eq!(synced.len(), 2);
    for (path, bytes) in synced {
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("_(no access)_"), "{path}: {text}");
        assert_eq!(vault.modified_ms(&path), Some(1_717_245_000_000), "{path}");
    }
}

#[test]
fn a_mention_inside_a_synced_block_becomes_a_link() {
    let original = with_children(block(
        "orig",
        "synced_block",
        json!({ "synced_from": null }),
    ));
    let router = Router::new(move |req| {
        let path = path_of(req);
        let list = |items: Vec<Json>| Some(ok_json(list_page(items, false, None)));
        match path {
            "search" => list(vec![
                workspace_page("p1", "Sync host"),
                workspace_page("p2", "Mentioned page"),
            ]),
            "pages/p1" => Some(ok_json(workspace_page("p1", "Sync host"))),
            "pages/p2" => Some(ok_json(workspace_page("p2", "Mentioned page"))),
            "blocks/p1/children" => list(vec![original.clone()]),
            "blocks/orig" => Some(ok_json(original.clone())),
            "blocks/orig/children" => list(vec![block(
                "para",
                "paragraph",
                json!({ "rich_text": [{
                    "type": "mention",
                    "mention": { "type": "page", "page": { "id": "p2" } },
                    "plain_text": "Mentioned page"
                }] }),
            )]),
            _ if path.contains("/children") => list(vec![]),
            _ => None,
        }
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    run_import(&ctx, &router, &notion_options("t"), &vault).unwrap();

    let synced = vault.read_file("Notion/Sync host synced block.md").unwrap();
    let synced = String::from_utf8(synced).unwrap();
    assert!(synced.contains("[[Notion/Mentioned page]]"), "{synced}");
}

// ---------------------------------------------------------------------------
// Meeting notes and toggleable headings
// ---------------------------------------------------------------------------

#[test]
fn meeting_notes_render_their_sections() {
    let router = Router::new(|req| {
        let path = path_of(req);
        if path == "blocks/sec-1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "s1",
                    "paragraph",
                    json!({ "rich_text": [rich("Discussed the plan")] }),
                )],
                false,
                None,
            )));
        }
        None
    });
    let client = NotionClient::new(&router, "t");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let counters = RefCell::new(HashMap::new());
    let meeting = json!({
        "object": "block", "id": "mtg", "type": "meeting_notes", "has_children": false,
        "meeting_notes": {
            "title": [rich("Weekly sync")],
            "status": "notes_ready",
            "children": { "summary_block_id": "sec-1" }
        }
    });
    let markdown = blocks::convert_blocks(&[meeting], &cc, &mut counters.borrow_mut());
    assert!(markdown.contains("## Weekly sync"), "{markdown}");
    assert!(markdown.contains("### Summary"), "{markdown}");
    assert!(markdown.contains("Discussed the plan"), "{markdown}");

    // Unready notes report a skip and leave a stub heading.
    let pending = json!({
        "object": "block", "id": "mtg2", "type": "meeting_notes", "has_children": false,
        "meeting_notes": { "title": [rich("Later")], "status": "transcribing" }
    });
    let markdown = blocks::convert_blocks(&[pending], &cc, &mut counters.borrow_mut());
    assert_eq!(markdown, "## Later");
    assert!(ctx
        .log()
        .iter()
        .any(|e| e.outcome == crate::error::LogOutcome::Skipped));
}

#[test]
fn toggleable_heading_children_continue_the_document() {
    let router = Router::new(|req| {
        let path = path_of(req);
        if path == "blocks/h1/children" {
            return Some(ok_json(list_page(
                vec![block(
                    "under",
                    "paragraph",
                    json!({ "rich_text": [rich("Under the heading")] }),
                )],
                false,
                None,
            )));
        }
        None
    });
    let client = NotionClient::new(&router, "t");
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    make_ctx!(&client, &ctx, &vault, cc);
    let mut heading = block(
        "h1",
        "heading_1",
        json!({ "rich_text": [rich("Folded")], "is_toggleable": true }),
    );
    heading["has_children"] = json!(true);
    let after = block(
        "next",
        "paragraph",
        json!({ "rich_text": [rich("Sibling")] }),
    );
    let counters = RefCell::new(HashMap::new());
    let markdown = blocks::convert_blocks(&[heading, after], &cc, &mut counters.borrow_mut());
    assert_eq!(
        markdown, "# Folded\n\nUnder the heading\n\nSibling",
        "{markdown}"
    );
}

// ---------------------------------------------------------------------------
// Duplicate handling and cancellation
// ---------------------------------------------------------------------------

#[test]
fn duplicate_skip_leaves_the_existing_note() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Dupe")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Dupe")));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    vault
        .write_file("Notion/Dupe.md", b"original", FileTimes::default())
        .unwrap();
    let ctx = ImportContext::new();
    let mut opts = notion_options("t");
    opts.duplicates = DuplicateHandling::Skip;
    run_import(&ctx, &router, &opts, &vault).unwrap();
    assert_eq!(
        vault.read_file("Notion/Dupe.md").unwrap(),
        b"original",
        "skipped notes are left alone"
    );
    assert_eq!(ctx.stats().skipped, 1);
}

#[test]
fn cancellation_stops_the_run() {
    let router = Router::new(|_req| {
        Some(ok_json(list_page(
            vec![
                workspace_page("p1", "First"),
                workspace_page("p2", "Second"),
            ],
            false,
            None,
        )))
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    ctx.cancel();
    let opts = notion_options("t");
    let error = run_import(&ctx, &router, &opts, &vault).unwrap_err();
    assert!(error.is_cancelled());
}

#[test]
fn progress_counts_selected_and_discovered_pages() {
    let router = Router::new(move |req| {
        let path = path_of(req);
        if path == "search" {
            return Some(ok_json(list_page(
                vec![workspace_page("p1", "Parent")],
                false,
                None,
            )));
        }
        if path == "pages/p1" {
            return Some(ok_json(workspace_page("p1", "Parent")));
        }
        if path == "pages/child-1" {
            return Some(ok_json(workspace_page("child-1", "Kid")));
        }
        if path == "blocks/p1/children" {
            return Some(ok_json(list_page(
                vec![with_children(block(
                    "child-1",
                    "child_page",
                    json!({ "title": "Kid" }),
                ))],
                false,
                None,
            )));
        }
        if path.contains("/children") {
            return Some(ok_json(list_page(vec![], false, None)));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let ctx = ImportContext::new();
    let opts = notion_options("t");
    run_import(&ctx, &router, &opts, &vault).unwrap();
    let stats = ctx.stats();
    assert!(stats.notes >= 2, "parent and child written: {stats:?}");
    assert!(
        stats.progress_total >= 2,
        "child discovered into the total: {stats:?}"
    );
}

// ---------------------------------------------------------------------------
// Transport injection
// ---------------------------------------------------------------------------

#[test]
fn default_transport_registry_round_trip() {
    let transport = MockTransport::always_json(200, json!({}));
    assert!(set_default_transport(Arc::new(transport)));
    assert!(default_transport().is_some());
    // A second install is refused; the first wins.
    let another = MockTransport::always_json(200, json!({}));
    assert!(!set_default_transport(Arc::new(another)));
}

#[test]
fn import_without_a_transport_is_a_clear_error() {
    // Only assert when this process has no default installed (the
    // OnceLock is process-wide and another test may install one first).
    if default_transport().is_none() {
        let vault = MemoryVaultWriter::new();
        let ctx = ImportContext::new();
        let opts = notion_options("t");
        let error = NotionApiImporter
            .import(&ctx, &crate::model::SourceRoot::new(vec![]), &opts, &vault)
            .unwrap_err();
        assert!(matches!(error, ImportError::Unsupported(_)), "{error}");
        assert!(error.to_string().contains("transport"), "{error}");
    }
}

// Hostile-server regressions (pagination, Retry-After, block graphs) live
// in child modules so they reuse the scaffolding above.
#[path = "block_graph_tests.rs"]
mod block_graph;
#[path = "hardening_tests.rs"]
mod hardening;
#[path = "regression_tests.rs"]
mod regressions;
