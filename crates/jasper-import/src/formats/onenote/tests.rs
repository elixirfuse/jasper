//! MockTransport-driven tests for the OneNote (Graph API) importer:
//! request shapes, discovery, `$skip` pagination, `@odata.nextLink`
//! paging, throttle retry, per-page failure resilience, hierarchical
//! paths, attachments, and ink.

use super::client::{GraphClient, GRAPH_ROOT, MAX_RETRY_ATTEMPTS};
use super::*;
use crate::context::{ImportContext, ImportHooks};
use crate::http::{HttpRequest, HttpResponse, HttpTransport, MockTransport};
use crate::options::ImportOptions;
use crate::vault::MemoryVaultWriter;
use serde_json::{json, Value as Json};
use std::sync::{Arc, Mutex};

// ---------------------------------------------------------------------------
// Scripted transport
// ---------------------------------------------------------------------------

/// One canned answer, or a computed one (page contents keyed by URL).
enum Answer {
    /// Responses served in order; the last one repeats forever.
    Sequence(Mutex<Vec<HttpResponse>>),
    Dynamic(Arc<dyn Fn(&HttpRequest) -> HttpResponse + Send + Sync>),
}

struct Scripted {
    routes: Vec<(String, Answer)>,
    requests: Mutex<Vec<HttpRequest>>,
}

impl Scripted {
    fn serve(&self, request: &HttpRequest) -> HttpResponse {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(request.clone());
        let url = &request.url;
        for (prefix, answer) in &self.routes {
            if !url.contains(prefix.as_str()) {
                continue;
            }
            return match answer {
                Answer::Sequence(responses) => {
                    let mut guard = responses.lock().unwrap();
                    if guard.len() > 1 {
                        guard.remove(0)
                    } else {
                        guard.first().cloned().unwrap_or_else(|| {
                            graph_error(500, "exhausted", "scripted answers ran out")
                        })
                    }
                }
                Answer::Dynamic(handler) => handler(request),
            };
        }
        panic!("no scripted answer for {}", url);
    }

    fn request_urls(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|request| request.url.clone())
            .collect()
    }

    fn request_count(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
    }

    fn all_requests_carry_the_bearer_token(&self, token: &str) -> bool {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .all(|request| request.header("Authorization") == Some(&format!("Bearer {token}")))
    }
}

impl HttpTransport for Scripted {
    fn request(&self, request: HttpRequest) -> crate::error::Result<HttpResponse> {
        Ok(self.serve(&request))
    }
}

fn json_response(status: u16, value: &Json) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(value).expect("json serializes"),
    }
}

fn text_response(status: u16, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".into(), "text/html".into())],
        body: body.as_bytes().to_vec(),
    }
}

fn bytes_response(status: u16, bytes: &[u8]) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![("Content-Type".into(), "application/octet-stream".into())],
        body: bytes.to_vec(),
    }
}

fn graph_error(status: u16, code: &str, message: &str) -> HttpResponse {
    json_response(
        status,
        &json!({"error": {"code": code, "message": message}}),
    )
}

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn options_with_token() -> ImportOptions {
    let mut options = ImportOptions::default();
    let mut map = serde_json::Map::new();
    map.insert("token".into(), json!("test-token"));
    options
        .format_options
        .insert("onenote".into(), Json::Object(map));
    options
}

fn options_with(extra: serde_json::Map<String, Json>) -> ImportOptions {
    let mut options = options_with_token();
    if let Json::Object(map) = options
        .format_options
        .get_mut("onenote")
        .expect("token map")
    {
        for (key, value) in extra {
            map.insert(key, value);
        }
    }
    options
}

fn section_json(id: &str, name: &str) -> Json {
    json!({"id": id, "displayName": name})
}

fn group_json(id: &str, name: &str, sections: Json, groups: Json) -> Json {
    json!({
        "id": id,
        "displayName": name,
        "sectionsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/{id}/sections"),
        "sectionGroupsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/{id}/sectionGroups"),
        "sections": sections,
        "sectionGroups": groups,
    })
}

fn notebook_json(id: &str, name: &str, groups: Json, sections: Json) -> Json {
    let mut notebook = group_json(id, name, sections, groups);
    notebook["sectionGroupsUrl"] = json!(format!(
        "{GRAPH_ROOT}/me/onenote/notebooks/{id}/sectionGroups"
    ));
    notebook
}

fn page_json(id: &str, title: &str, level: u64) -> Json {
    json!({
        "id": id,
        "title": title,
        "createdDateTime": "2024-03-01T09:12:00Z",
        "lastModifiedDateTime": "2024-03-04T18:40:00Z",
        "level": level,
        "order": 0,
        "contentUrl": format!("{GRAPH_ROOT}/me/onenote/pages/{id}/content"),
    })
}

/// A minimal page body: HTML plus an (empty) ink part, as
/// `?includeInkML=true` answers.
fn page_content_html(body_html: &str) -> String {
    format!(
        "--BatchBoundary\nContent-Type: text/html\n\n\
         <html><head><title>ignored</title></head><body>{body_html}</body></html>\n\
         --BatchBoundary\nContent-Type: application/inkml+xml\n\n\
         <inkml:ink xmlns:inkml=\"http://www.w3.org/2003/InkML\"></inkml:ink>\n"
    )
}

fn page_content_with_ink(body_html: &str, inkml: &str) -> String {
    format!(
        "--BatchBoundary\nContent-Type: text/html\n\n\
         <html><body>{body_html}</body></html>\n\
         --BatchBoundary\nContent-Type: application/inkml+xml\n\n{inkml}\n"
    )
}

/// Page contents keyed by page id; the closure builds the FULL page
/// body (multipart HTML+ink), as `page_content_html` does.
fn content_route(html_of: Arc<dyn Fn(&str) -> String + Send + Sync>) -> (String, Answer) {
    (
        "/content?includeInkML".to_string(),
        Answer::Dynamic(Arc::new(move |request: &HttpRequest| {
            // .../pages/{id}/content?includeInkML=true
            let rest = request.url.split("/pages/").nth(1).unwrap_or_default();
            let id = rest.split('/').next().unwrap_or_default();
            text_response(200, &html_of(id))
        })),
    )
}

/// One notebook ("Work") holding a section group ("Projects") with one
/// section ("Roadmap"), reachable entirely from the top-level expand.
fn work_notebook(section: Json) -> Json {
    notebook_json(
        "notebook",
        "Work",
        json!([group_json("group", "Projects", json!([section]), json!([]))]),
        json!([]),
    )
}

fn notebooks_answer(value: Json) -> HttpResponse {
    json_response(200, &value)
}

fn pages_answer(pages: Vec<Json>) -> HttpResponse {
    json_response(200, &json!({"value": pages}))
}

fn run(
    transport: &Scripted,
    options: &ImportOptions,
    ctx: &ImportContext,
    vault: &MemoryVaultWriter,
) -> crate::error::Result<()> {
    run_import_with_time(ctx, transport, options, vault, Some(Arc::new(|_| {})))
}

fn snapshot_paths(vault: &MemoryVaultWriter) -> Vec<String> {
    let mut paths: Vec<String> = vault.snapshot().into_iter().map(|(path, _)| path).collect();
    paths.sort();
    paths
}

/// The default transport script behind most end-to-end tests: one
/// notebook ("Work" > "Projects" > "Roadmap"), and page contents
/// generated per id (the closure builds the full page body).
fn simple_transport(
    pages: Vec<Json>,
    body_html_of: Arc<dyn Fn(&str) -> String + Send + Sync>,
) -> Scripted {
    Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [work_notebook(section_json("section", "Roadmap"))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(pages)])),
            ),
            content_route(body_html_of),
        ],
        requests: Mutex::new(Vec::new()),
    }
}

// ---------------------------------------------------------------------------
// Request shapes
// ---------------------------------------------------------------------------

#[test]
fn request_shapes_carry_the_bearer_token_and_graph_paths() {
    let transport = simple_transport(vec![], Arc::new(|_id| String::new()));

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let urls = transport.request_urls();
    assert!(
        urls[0].starts_with(&format!("{GRAPH_ROOT}/me/onenote/notebooks?")),
        "{urls:?}"
    );
    assert!(
        urls[0].contains("%24expand="),
        "expanded params encode `$`: {urls:?}"
    );
    assert!(urls[0].contains("lastModifiedDateTime+DESC"), "{urls:?}");
    assert!(urls[0].contains("%24orderby="), "{urls:?}");
    assert!(
        transport.all_requests_carry_the_bearer_token("test-token"),
        "every request carries the access token"
    );
}

#[test]
fn a_missing_token_is_a_configuration_error() {
    let options = ImportOptions::default();
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let transport = simple_transport(vec![], Arc::new(|_id| String::new()));
    let error = run(&transport, &options, &ctx, &vault).unwrap_err();
    assert!(error.to_string().contains("format_options"), "{error}");
    assert_eq!(transport.request_count(), 0, "no requests without a token");
}

#[test]
fn an_unwired_transport_reports_how_to_wire_one() {
    let importer = OneNoteImporter;
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let source = crate::model::SourceRoot::new(Vec::new());
    let error = importer.import(&ctx, &source, &options_with_token(), &vault);
    match error {
        Err(crate::error::ImportError::Unsupported(message)) => {
            assert!(message.contains("set_default_transport"), "{message}");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// Discovery and import
// ---------------------------------------------------------------------------

#[test]
fn a_full_import_walks_notebook_group_section_and_pages() {
    let transport = simple_transport(
        vec![
            page_json("page-top", "Top", 0),
            page_json("page-sub", "Sub", 1),
        ],
        Arc::new(|id| page_content_html(&format!("<p data-tag=\"to-do\">Buy {id} milk</p>"))),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let paths = snapshot_paths(&vault);
    // A top-level page with a sub-page below it owns a folder.
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Top.md".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Sub.md".to_string()),
        "{paths:?}"
    );

    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Top/Top.md")
            .unwrap(),
    )
    .unwrap();
    assert!(note.contains("onenote-id: page-top"), "{note}");
    assert!(note.contains("- [ ] Buy page-top milk"), "{note}");

    let urls = transport.request_urls();
    assert!(
        urls.iter()
            .any(|url| url.contains("/onenote/sections/section/pages")
                && url.contains("%24top=100")
                && url.contains("%24skip=0")
                && url.contains("pagelevel=true")
                && url.contains("%24orderby=order")),
        "{urls:?}"
    );
    assert!(
        urls.iter().any(|url| url
            == &format!("{GRAPH_ROOT}/me/onenote/pages/page-top/content?includeInkML=true")),
        "{urls:?}"
    );
    assert!(transport.all_requests_carry_the_bearer_token("test-token"));
}

#[test]
fn nested_section_groups_are_read_from_their_own_collections() {
    // The top-level expand reaches one group deep; the deeper group comes
    // from the parent's sectionGroupsUrl.
    // The notebook expand reaches one level deep: "Middle" arrives with
    // its own (shallow) child group, whose sections only the group's own
    // sectionGroups collection can deliver.
    let shallow_deep = json!({
        "id": "deep",
        "displayName": "Inner",
        "sectionsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/deep/sections"),
        "sectionGroupsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/deep/sectionGroups"),
        "sections": [],
        "sectionGroups": [],
    });
    let middle = json!({
        "id": "middle",
        "displayName": "Middle",
        "sectionsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/middle/sections"),
        "sectionGroupsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/middle/sectionGroups"),
        "sections": [],
        "sectionGroups": [shallow_deep],
    });
    let expanded_deep = group_json(
        "deep",
        "Inner",
        json!([section_json("deep-section", "Deep")]),
        json!([]),
    );
    let outer = json!({
        "id": "outer",
        "displayName": "Outer",
        "sectionGroupsUrl": format!("{GRAPH_ROOT}/me/onenote/sectionGroups/outer/sectionGroups"),
        "sections": [],
        "sectionGroups": [middle],
    });
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json("notebook", "Work", json!([outer]), json!([]))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/outer/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(
                    200,
                    &json!({"value": [middle]}),
                )])),
            ),
            (
                "/onenote/sectionGroups/middle/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(
                    200,
                    &json!({"value": [expanded_deep]}),
                )])),
            ),
            (
                "/onenote/sectionGroups/deep/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/deep-section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "d1",
                    "Deep page",
                    0,
                )])])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    eprintln!("DBGSTATS {:?}", ctx.stats());
    eprintln!("DBGLOG {:?}", ctx.log());
    let paths = snapshot_paths(&vault);
    assert!(
        paths.contains(&"OneNote/Work/Outer/Middle/Inner/Deep/Deep page.md".to_string()),
        "{paths:?}"
    );
    let urls = transport.request_urls();
    assert!(
        urls.iter()
            .any(|url| url.contains("/onenote/sectionGroups/middle/sectionGroups?%24expand=")),
        "{urls:?}"
    );
}

#[test]
fn selection_filters_limit_notebooks_and_sections() {
    let notebooks = json!({
        "value": [
            notebook_json("nb-a", "A", json!([]), json!([section_json("sec-a", "A section")])),
            notebook_json("nb-b", "B", json!([]), json!([section_json("sec-b", "B section")])),
        ]
    });

    let mut extra = serde_json::Map::new();
    extra.insert("notebook_ids".into(), json!(["nb-b"]));
    let options = options_with(extra);

    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(notebooks.clone())])),
            ),
            (
                "/onenote/sections/sec-b/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "b1", "B page", 0,
                )])])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options, &ctx, &vault).unwrap();

    let urls = transport.request_urls();
    assert!(
        !urls.iter().any(|url| url.contains("/sections/sec-a/")),
        "notebook filter excluded sec-a: {urls:?}"
    );
    assert!(
        vault.exists("OneNote/B/B section/B page.md"),
        "{:?}",
        snapshot_paths(&vault)
    );

    // A section filter wins regardless of notebooks.
    let mut extra = serde_json::Map::new();
    extra.insert("section_ids".into(), json!(["sec-b"]));
    let options = options_with(extra);
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(notebooks)])),
            ),
            (
                "/onenote/sections/sec-b/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "b1", "B page", 0,
                )])])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options, &ctx, &vault).unwrap();
    assert!(
        vault.exists("OneNote/B/B section/B page.md"),
        "{:?}",
        snapshot_paths(&vault)
    );
}

#[test]
fn an_empty_notebook_list_reports_nothing_to_do() {
    let transport = Scripted {
        routes: vec![(
            "/onenote/notebooks".to_string(),
            Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({"value": []}))])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    assert_eq!(ctx.stats().notes, 0);
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.name.contains("No OneNote sections")),
        "{:?}",
        ctx.log()
    );
}

// ---------------------------------------------------------------------------
// Pagination
// ---------------------------------------------------------------------------

#[test]
fn sections_paginate_with_skip_until_a_short_batch() {
    // 250 pages: three requests ($skip 0, 100, 200).
    let pages: Vec<Json> = (0..250)
        .map(|index| page_json(&format!("p{index}"), &format!("Page {index}"), 0))
        .collect();
    let remaining = Arc::new(Mutex::new(pages));
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json("nb", "Work", json!([]), json!([section_json("sec", "Roadmap")]))]
                }))])),
            ),
            (
                "/onenote/sections/sec/pages".to_string(),
                Answer::Dynamic({
                    let remaining = remaining.clone();
                    Arc::new(move |_request| {
                        let mut guard = remaining.lock().unwrap();
                        let take = 100.min(guard.len());
                        let batch: Vec<Json> = guard.drain(..take).collect();
                        pages_answer(batch)
                    })
                }),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let skips: Vec<String> = transport
        .request_urls()
        .iter()
        .filter(|url| url.contains("/pages?"))
        .filter_map(|url| {
            url.split('&')
                .find(|part| part.starts_with("%24skip="))
                .map(|part| part.trim_start_matches("%24skip=").to_string())
        })
        .collect();
    assert_eq!(skips, vec!["0", "100", "200"], "{skips:?}");
    assert_eq!(ctx.stats().notes, 250);
}

#[test]
fn a_repeated_full_batch_stops_the_walk() {
    // A server that ignores $skip answers the same first 100 forever;
    // the walk stops after the repeated full batch, keeping 100 pages.
    let first: Vec<Json> = (0..100)
        .map(|index| page_json(&format!("p{index}"), &format!("Page {index}"), 0))
        .collect();
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json("nb", "Work", json!([]), json!([section_json("sec", "Roadmap")]))]
                }))])),
            ),
            (
                "/onenote/sections/sec/pages".to_string(),
                Answer::Dynamic({
                    let first = Arc::new(first);
                    Arc::new(move |_request| pages_answer((*first).clone()))
                }),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let page_list_calls = transport
        .request_urls()
        .iter()
        .filter(|url| url.contains("/pages?"))
        .count();
    assert_eq!(page_list_calls, 2, "stops after the repeated batch");
    assert_eq!(ctx.stats().notes, 100, "each page read is kept once");
}

#[test]
fn notebook_listings_follow_next_link() {
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks?".to_string(),
                Answer::Sequence(Mutex::new(vec![
                    json_response(
                        200,
                        &json!({
                            "value": [notebook_json("nb-a", "A", json!([]), json!([section_json("sec-a", "A section")]))],
                            "@odata.nextLink": format!("{GRAPH_ROOT}/me/onenote/notebooks?%24skiptoken=2"),
                        }),
                    ),
                    json_response(
                        200,
                        &json!({
                            "value": [notebook_json("nb-b", "B", json!([]), json!([section_json("sec-b", "B section")]))],
                        }),
                    ),
                ])),
            ),
            (
                "/onenote/sections/sec-a/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "a1", "A page", 0,
                )])])),
            ),
            (
                "/onenote/sections/sec-b/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "b1", "B page", 0,
                )])])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    assert!(
        vault.exists("OneNote/A/A section/A page.md"),
        "{:?}",
        snapshot_paths(&vault)
    );
    assert!(
        vault.exists("OneNote/B/B section/B page.md"),
        "{:?}",
        snapshot_paths(&vault)
    );
    assert!(
        transport
            .request_urls()
            .iter()
            .any(|url| url.contains("%24skiptoken=2")),
        "the next link was followed verbatim"
    );
}

#[test]
fn progress_totals_grow_per_section_then_tick_to_a_fixed_total() {
    #[derive(Default)]
    struct Spy {
        reports: Mutex<Vec<(u64, u64)>>,
    }
    impl ImportHooks for Spy {
        fn on_progress(&self, current: u64, total: u64) {
            self.reports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push((current, total));
        }
    }

    let spy = Arc::new(Spy::default());
    let ctx = ImportContext::with_hooks(spy.clone());

    let page_ids = |prefix: &str, count: usize| -> Vec<Json> {
        (0..count)
            .map(|index| page_json(&format!("{prefix}{index}"), &format!("{prefix} {index}"), 0))
            .collect()
    };
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json("nb", "Work", json!([]), json!([
                        section_json("a", "A"),
                        section_json("b", "B"),
                        section_json("c", "C"),
                    ]))]
                }))])),
            ),
            (
                "/onenote/sections/a/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(page_ids("a", 3))])),
            ),
            (
                "/onenote/sections/b/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(page_ids("b", 5))])),
            ),
            (
                "/onenote/sections/c/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(page_ids("c", 2))])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let reports = spy
        .reports
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone();
    let growing: Vec<u64> = reports
        .iter()
        .filter(|&&(current, _)| current == 0)
        .map(|&(_, total)| total)
        .collect();
    assert_eq!(
        growing,
        vec![3, 8, 10, 10],
        "the total grows with each section read"
    );
    let importing: Vec<(u64, u64)> = reports
        .iter()
        .filter(|&&(current, _)| current > 0)
        .copied()
        .collect();
    assert!(
        importing.iter().all(|&(_, total)| total == 10),
        "the total stays fixed while importing: {importing:?}"
    );
    let current: Vec<u64> = importing.iter().map(|&(current, _)| current).collect();
    assert_eq!(current, Vec::from_iter(1u64..=10), "{current:?}");
}

// ---------------------------------------------------------------------------
// Throttling and retries
// ---------------------------------------------------------------------------

#[test]
fn throttling_waits_for_retry_after_then_succeeds() {
    let transport = Scripted {
        routes: vec![(
            "/onenote/notebooks".to_string(),
            Answer::Sequence(Mutex::new(vec![
                {
                    let mut throttled = json_response(429, &json!({"value": []}));
                    throttled.headers.push(("Retry-After".into(), "3".into()));
                    throttled
                },
                notebooks_answer(json!({"value": []})),
            ])),
        )],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = waits.clone();
    let options = options_with_token();
    let sleep: client::SleepFn = Arc::new(move |seconds| {
        recorded
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(seconds);
    });
    run_import_with_time(&ctx, &transport, &options, &vault, Some(sleep)).unwrap();

    assert_eq!(transport.request_count(), 2, "throttled once, then success");
    assert_eq!(*waits.lock().unwrap(), vec![3.0], "honors Retry-After");
}

#[test]
fn throttled_code_20166_on_a_503_is_treated_as_throttling() {
    let transport = Scripted {
        routes: vec![(
            "/onenote/notebooks".to_string(),
            Answer::Sequence(Mutex::new(vec![
                graph_error(503, "20166", "throttled"),
                notebooks_answer(json!({"value": []})),
            ])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let options = options_with_token();
    run_import_with_time(&ctx, &transport, &options, &vault, Some(Arc::new(|_| {}))).unwrap();
    assert_eq!(transport.request_count(), 2);
}

#[test]
fn throttled_requests_are_bounded_even_inside_a_run() {
    let transport = Scripted {
        routes: vec![(
            "/onenote/notebooks".to_string(),
            Answer::Dynamic(Arc::new(|_request| {
                let mut throttled = json_response(429, &json!({"value": []}));
                throttled.headers.push(("Retry-After".into(), "0".into()));
                throttled
            })),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let options = options_with_token();
    let error = run_import_with_time(&ctx, &transport, &options, &vault, Some(Arc::new(|_| {})))
        .unwrap_err();
    assert!(error.to_string().contains("still rate limited"), "{error}");
    assert_eq!(
        transport.request_count(),
        1 + client::MAX_THROTTLE_WAITS as usize,
        "one initial call plus the bounded waits"
    );
}

#[test]
fn throttled_background_reads_refuse_at_once() {
    let transport = MockTransport::always_json(
        429,
        json!({"error": {"code": "20166", "message": "throttled"}}),
    );
    let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
    let error = client.fetch_wrapped(
        None,
        "https://graph.microsoft.com/v1.0/list",
        &mut Vec::new(),
    );
    assert!(error.is_err(), "no run context: no waiting");
}

#[test]
fn settled_statuses_fail_without_retry() {
    for status in [403u16, 404u16] {
        let transport = Scripted {
            routes: vec![(
                "/list".to_string(),
                Answer::Sequence(Mutex::new(vec![graph_error(status, "40004", "no scopes")])),
            )],
            requests: Mutex::new(Vec::new()),
        };
        let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
        let error = client.fetch_wrapped(
            None,
            "https://graph.microsoft.com/v1.0/list",
            &mut Vec::new(),
        );
        assert!(error.is_err());
        assert_eq!(
            transport.request_count(),
            1,
            "status {status} is not retried"
        );
    }
}

#[test]
fn the_scope_refused_code_fails_whatever_status_carries_it() {
    let transport = Scripted {
        routes: vec![(
            "/list".to_string(),
            Answer::Sequence(Mutex::new(vec![graph_error(400, "40004", "no scopes")])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
    let error = client.fetch_wrapped(
        None,
        "https://graph.microsoft.com/v1.0/list",
        &mut Vec::new(),
    );
    assert!(error.is_err());
    assert_eq!(transport.request_count(), 1);
}

#[test]
fn transient_failures_retry_within_the_budget() {
    for status in [400u16, 503u16] {
        let transport = Scripted {
            routes: vec![(
                "/list".to_string(),
                Answer::Sequence(Mutex::new(vec![graph_error(status, "19999", "transient")])),
            )],
            requests: Mutex::new(Vec::new()),
        };
        let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
        let error = client.fetch_wrapped(
            None,
            "https://graph.microsoft.com/v1.0/list",
            &mut Vec::new(),
        );
        assert!(error.is_err(), "status {status} eventually fails");
        assert_eq!(
            transport.request_count(),
            MAX_RETRY_ATTEMPTS as usize,
            "status {status}: {MAX_RETRY_ATTEMPTS} attempts, no more"
        );
    }
}

#[test]
fn a_rejected_token_reports_the_host_side_refresh() {
    let transport = Scripted {
        routes: vec![(
            "/list".to_string(),
            Answer::Sequence(Mutex::new(vec![graph_error(
                401,
                "InvalidAuthenticationToken",
                "expired",
            )])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
    let error = client
        .fetch_wrapped(
            None,
            "https://graph.microsoft.com/v1.0/list",
            &mut Vec::new(),
        )
        .unwrap_err();
    assert!(error.to_string().contains("format_options"), "{error}");
    assert_eq!(transport.request_count(), 1, "refreshing is the host's job");
}

#[test]
fn attachment_spacing_grows_after_throttling_and_shrinks_after_downloads() {
    let transport = Scripted {
        routes: vec![(
            "/resource".to_string(),
            Answer::Sequence(Mutex::new(vec![
                {
                    let mut throttled = graph_error(429, "20166", "throttled");
                    throttled.headers.push(("Retry-After".into(), "2".into()));
                    throttled
                },
                {
                    let mut throttled = graph_error(429, "20166", "throttled");
                    throttled.headers.push(("Retry-After".into(), "0".into()));
                    throttled
                },
                bytes_response(200, &[1, 2, 3]),
                bytes_response(200, &[4, 5, 6]),
            ])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let waits = Arc::new(Mutex::new(Vec::new()));
    let recorded = waits.clone();
    let client = GraphClient::with_time(
        &transport,
        "t",
        Arc::new(move |seconds| {
            recorded
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(seconds);
        }),
    );
    let ctx = ImportContext::new();

    assert_eq!(client.throttle_spacing_ms(), 0.0);
    // The download itself retries through two throttle answers.
    let bytes = client
        .download_attachment(&ctx, "https://graph.microsoft.com/v1.0/resource", "f.bin")
        .unwrap();
    assert_eq!(bytes, &[1, 2, 3]);
    assert_eq!(
        *waits.lock().unwrap(),
        vec![2.0, 0.0],
        "Retry-After honored"
    );
    assert_eq!(
        client.throttle_spacing_ms(),
        500.0,
        "two throttles added two steps, the clean download released one"
    );
    assert_eq!(transport.request_count(), 3);

    let bytes = client
        .download_attachment(&ctx, "https://graph.microsoft.com/v1.0/resource", "f.bin")
        .unwrap();
    assert_eq!(bytes, &[4, 5, 6]);
    assert_eq!(
        client.throttle_spacing_ms(),
        0.0,
        "another clean download releases the rest"
    );
}

// ---------------------------------------------------------------------------
// Failure resilience
// ---------------------------------------------------------------------------

#[test]
fn pages_that_will_not_convert_are_reported_without_ending_the_import() {
    let transport = simple_transport(
        Vec::from_iter(
            (0..8).map(|index| page_json(&format!("p{index}"), &format!("Page {index}"), 0)),
        ),
        Arc::new(|_id| "not a multipart document".to_string()),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let stats = ctx.stats();
    assert_eq!(stats.failed, 8, "every page is reported");
    assert_eq!(stats.skipped, 0, "no page is abandoned as collateral");
    assert_eq!(stats.notes, 0);
}

#[test]
fn six_environment_failures_in_a_row_stop_and_skip_the_rest() {
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [work_notebook(section_json("section", "Roadmap"))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(Vec::from_iter((0..8).map(
                    |index| page_json(&format!("p{index}"), &format!("Page {index}"), 0),
                )))])),
            ),
            (
                "/content?includeInkML".to_string(),
                Answer::Dynamic(Arc::new(|_request| graph_error(500, "19999", "broken"))),
            ),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let stats = ctx.stats();
    assert_eq!(
        stats.failed, 6,
        "stops once six in a row failed the same way"
    );
    assert_eq!(stats.skipped, 2, "and says what it gave up on");
    assert!(
        ctx.log()
            .iter()
            .any(|entry| entry.reason.as_deref() == Some("too many consecutive failures")),
        "{:?}",
        ctx.log()
    );
}

#[test]
fn a_section_read_failure_is_skipped_and_the_rest_still_imports() {
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json("nb", "Work", json!([]), json!([
                        section_json("bad", "Broken section"),
                        section_json("good", "Good section"),
                    ]))]
                }))])),
            ),
            (
                "/onenote/sections/bad/pages".to_string(),
                Answer::Dynamic(Arc::new(|_request| graph_error(500, "19999", "broken"))),
            ),
            (
                "/onenote/sections/good/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "g1",
                    "Good page",
                    0,
                )])])),
            ),
            content_route(Arc::new(|id| page_content_html(&format!("<p>{id}</p>")))),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    assert_eq!(ctx.stats().failed, 1, "the section failure is reported");
    assert!(
        vault.exists("OneNote/Work/Good section/Good page.md"),
        "{:?}",
        snapshot_paths(&vault)
    );
}

#[test]
fn cancellation_between_pages_ends_the_run() {
    let transport = simple_transport(
        vec![page_json("p0", "P0", 0), page_json("p1", "P1", 0)],
        Arc::new(|id| page_content_html(&format!("<p>{id}</p>"))),
    );

    let ctx = ImportContext::new();
    ctx.cancel();
    let vault = MemoryVaultWriter::new();
    let error = run(&transport, &options_with_token(), &ctx, &vault);
    assert!(error.is_err(), "cancelled run reports cancellation");
    assert_eq!(vault.file_count(), 0);
}

#[test]
fn untitled_pages_get_timestamped_names() {
    let transport = simple_transport(
        vec![page_json("p0", "", 0), page_json("p1", "   ", 0)],
        Arc::new(|id| page_content_html(&format!("<p>{id}</p>"))),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let paths = snapshot_paths(&vault);
    let untitled: Vec<&String> = paths.iter().filter(|p| p.contains("Untitled-")).collect();
    assert_eq!(untitled.len(), 2, "{paths:?}");
    for path in untitled {
        // Two untitled pages in the same second share a timestamp; the
        // second takes a create-copy suffix.
        let stem = path.rsplit('/').next().unwrap_or_default();
        let stem = stem.trim_end_matches(".md");
        let stem = stem.strip_suffix(" 1").unwrap_or(stem);
        assert!(
            stem.starts_with("Untitled-2")
                && stem.len() == "20240101120000".len() + "Untitled-".len(),
            "{stem}"
        );
    }
}

// ---------------------------------------------------------------------------
// Hierarchical paths (the reference hierarchy tests, end to end)
// ---------------------------------------------------------------------------

#[test]
fn subpages_nest_under_every_page_above_them() {
    let transport = simple_transport(
        vec![
            page_json("top", "Top", 0),
            page_json("sub", "Sub", 1),
            page_json("subsub", "SubSub", 2),
            page_json("back", "Back to sub", 1),
            page_json("other", "Another top", 0),
        ],
        Arc::new(|id| page_content_html(&format!("<p>{id}</p>"))),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    eprintln!("DBGSTATS {:?}", ctx.stats());
    eprintln!("DBGLOG {:?}", ctx.log());
    let paths = snapshot_paths(&vault);
    // A page with children of its own owns a folder named after it.
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Top.md".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Sub.md".to_string()),
        "{paths:?}"
    );
    // The third level belongs under both of its ancestors.
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Sub/SubSub.md".to_string()),
        "{paths:?}"
    );
    // A page returning to a shallower level goes back to that level's folder.
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Top/Back to sub.md".to_string()),
        "{paths:?}"
    );
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Another top.md".to_string()),
        "{paths:?}"
    );
}

#[test]
fn a_subpage_whose_parent_is_missing_stays_under_the_page_it_follows() {
    let transport = simple_transport(
        vec![
            page_json("top", "Top", 0),
            page_json("sub", "Sub", 1),
            page_json("subsub", "SubSub", 2),
            page_json("back", "Back to sub", 1),
            page_json("other", "Another top", 0),
            // Second-level page with no first-level page above it.
            page_json("orphan", "Orphan", 2),
        ],
        Arc::new(|id| page_content_html(&format!("<p>{id}</p>"))),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let paths = snapshot_paths(&vault);
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Another top/Orphan.md".to_string()),
        "{paths:?}"
    );
}

// ---------------------------------------------------------------------------
// Attachments and ink
// ---------------------------------------------------------------------------

#[test]
fn attachments_and_images_are_downloaded_and_embedded() {
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [work_notebook(section_json("section", "Roadmap"))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "p1", "Recipes", 0,
                )])])),
            ),
            content_route(Arc::new(|_id| {
                page_content_html(
                    "<p>Before</p>\
                     <object data-attachment=\"Audio Recording.3GP\" data=\"https://graph.microsoft.com/v1.0/me/onenote/resources/audio/$value\" />\
                     <p>Between</p>\
                     <img data-fullres-src=\"https://graph.microsoft.com/v1.0/me/onenote/resources/img1/$value\" data-fullres-src-type=\"image/png\" alt=\"OCR text [scan]\">\
                     <p>After</p>",
                )
            })),
            (
                "/onenote/resources/audio/$value".to_string(),
                Answer::Sequence(Mutex::new(vec![bytes_response(200, &[1, 2, 3])])),
            ),
            (
                "/onenote/resources/img1/$value".to_string(),
                Answer::Sequence(Mutex::new(vec![bytes_response(200, &[9, 8, 7])])),
            ),
        ],
        requests: Mutex::new(Vec::new()),
    };

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let paths = snapshot_paths(&vault);
    let folder = "OneNote/Work/Projects/Roadmap";
    assert!(
        paths.contains(&format!("{folder}/Audio Recording.3GP")),
        "the recording lands beside its note: {paths:?}"
    );
    assert_eq!(
        vault
            .read_file(&format!("{folder}/Audio Recording.3GP"))
            .unwrap(),
        &[1, 2, 3]
    );
    assert!(
        paths
            .iter()
            .any(|path| path.starts_with(&format!("{folder}/Recipes image "))
                && path.ends_with(".png")),
        "the image uses its resource identity: {paths:?}"
    );
    assert_eq!(
        vault
            .read_file(&format!("{folder}/Recipes image {}.png", image_key()))
            .unwrap(),
        &[9, 8, 7]
    );

    let note =
        String::from_utf8(vault.read_file(&format!("{folder}/Recipes.md")).unwrap()).unwrap();
    assert!(note.contains("![[Audio Recording.3GP]]"), "{note}");
    assert!(
        note.contains(&format!(
            "![]({}/Recipes%20image%20{}.png)",
            convert::encode_uri(folder),
            image_key()
        )),
        "the image points at its vault path: {note}"
    );
    assert!(
        !note.contains("OCR text"),
        "OneNote's OCR alt text never carries over: {note}"
    );
    assert_eq!(ctx.stats().attachments, 2);

    // The attachment downloads carried the token too.
    assert!(transport.all_requests_carry_the_bearer_token("test-token"));
}

#[test]
fn incompatible_attachments_are_skipped_until_asked_for() {
    let build = || Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [work_notebook(section_json("section", "Roadmap"))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![page_json(
                    "p1", "Budget", 0,
                )])])),
            ),
            content_route(Arc::new(|_id| {
                page_content_html(
                    "<object data-attachment=\"budget.xlsx\" data=\"https://graph.microsoft.com/v1.0/me/onenote/resources/x/$value\"><p>Fallback</p></object>",
                )
            })),
            (
                "/onenote/resources/x/$value".to_string(),
                Answer::Sequence(Mutex::new(vec![bytes_response(200, &[4, 4])])),
            ),
        ],
        requests: Mutex::new(Vec::new()),
    };

    // Off by default: passed over, not reported failed, fallback stays.
    let transport = build();
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    assert_eq!(ctx.stats().failed, 0);
    assert_eq!(ctx.stats().attachments, 0);
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Budget.md")
            .unwrap(),
    )
    .unwrap();
    assert!(note.contains("Fallback"), "{note}");
    assert!(!note.contains("budget.xlsx"), "{note}");

    // With the option on: downloaded and embedded.
    let transport = build();
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    let mut extra = serde_json::Map::new();
    extra.insert("import_incompatible_attachments".into(), json!(true));
    run(&transport, &options_with(extra), &ctx, &vault).unwrap();
    assert_eq!(ctx.stats().attachments, 1);
    assert!(
        vault.exists("OneNote/Work/Projects/Roadmap/budget.xlsx"),
        "{:?}",
        snapshot_paths(&vault)
    );
}

#[test]
fn an_attachment_without_a_download_url_is_reported() {
    let transport = simple_transport(
        vec![page_json("p1", "Docs", 0)],
        Arc::new(|_id| {
            page_content_html("<object data-attachment=\"Document.pdf\"><p>Fallback</p></object>")
        }),
    );
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    assert_eq!(ctx.stats().failed, 1, "the missing URL is reported");
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Docs.md")
            .unwrap(),
    )
    .unwrap();
    assert!(note.contains("Fallback"), "fallback content stays: {note}");
}

#[test]
fn an_image_without_a_download_url_is_reported_not_lost() {
    let transport = simple_transport(
        vec![page_json("p1", "Scans", 0)],
        Arc::new(|_id| page_content_html("<p>Before</p><img alt=\"Missing [scan]\"><p>After</p>")),
    );
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    assert_eq!(ctx.stats().failed, 1);
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Scans.md")
            .unwrap(),
    )
    .unwrap();
    assert!(note.contains("Before") && note.contains("After"), "{note}");
}

#[test]
fn youtube_iframes_become_embeds_and_others_become_links() {
    let transport = simple_transport(
        vec![page_json("p1", "Videos", 0)],
        Arc::new(|_id| {
            page_content_html(
                "<iframe src=\"https://www.youtube.com/watch?v=x\" />\
                 <iframe src=\"https://vimeo.com/1\" />",
            )
        }),
    );
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Videos.md")
            .unwrap(),
    )
    .unwrap();
    assert!(
        note.contains("![Embedded YouTube video](https://www.youtube.com/watch?v=x)"),
        "{note}"
    );
    assert!(note.contains("](https://vimeo.com/1)"), "{note}");
}

#[test]
fn inkml_becomes_an_svg_attachment_embedded_at_the_end() {
    let inkml = "<inkml:ink xmlns:inkml=\"http://www.w3.org/2003/InkML\">\
                 <inkml:trace brushRef=\"none\">0 0,10 5,20 10</inkml:trace>\
                 </inkml:ink>";
    let transport = simple_transport(
        vec![page_json("p1", "Sketch", 0)],
        Arc::new(move |_id| page_content_with_ink("<p>A drawing</p>", inkml)),
    );
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let paths = snapshot_paths(&vault);
    assert!(
        paths.contains(&"OneNote/Work/Projects/Roadmap/Sketch - Ink.svg".to_string()),
        "{paths:?}"
    );
    let svg = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Sketch - Ink.svg")
            .unwrap(),
    )
    .unwrap();
    assert!(
        svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""),
        "{svg}"
    );
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Sketch.md")
            .unwrap(),
    )
    .unwrap();
    assert!(
        note.contains("![[OneNote/Work/Projects/Roadmap/Sketch - Ink.svg]]"),
        "{note}"
    );
    assert_eq!(ctx.stats().attachments, 1);
}

#[test]
fn image_names_come_from_the_resource_identity() {
    let key_of = |resource: &str| {
        // The key digests the resource identity (the path segment), not
        // the whole URL.
        let digest = super::sha2::digest(resource.as_bytes());
        digest
            .iter()
            .take(8)
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    };
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [work_notebook(section_json("section", "Roadmap"))]
                }))])),
            ),
            (
                "/onenote/sectionGroups/group/sectionGroups".to_string(),
                Answer::Sequence(Mutex::new(vec![json_response(200, &json!({"value": []}))])),
            ),
            (
                "/onenote/sections/section/pages".to_string(),
                Answer::Sequence(Mutex::new(vec![pages_answer(vec![
                    page_json("p1", "One", 0),
                    page_json("p2", "Two", 0),
                ])])),
            ),
            content_route(Arc::new(|id| {
                if id == "p1" {
                    page_content_html(&image_tag("alpha"))
                } else {
                    page_content_html(&image_tag("beta"))
                }
            })),
            (
                "/onenote/resources/alpha/$value".to_string(),
                Answer::Sequence(Mutex::new(vec![bytes_response(200, &[1])])),
            ),
            (
                "/onenote/resources/beta/$value".to_string(),
                Answer::Sequence(Mutex::new(vec![bytes_response(200, &[2])])),
            ),
        ],
        requests: Mutex::new(Vec::new()),
    };
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();

    let alpha = format!(
        "OneNote/Work/Projects/Roadmap/One image {}.png",
        key_of("alpha")
    );
    let beta = format!(
        "OneNote/Work/Projects/Roadmap/Two image {}.png",
        key_of("beta")
    );
    assert!(vault.exists(&alpha), "{:?}", snapshot_paths(&vault));
    assert!(vault.exists(&beta), "{:?}", snapshot_paths(&vault));
    assert_ne!(alpha, beta, "distinct resources never share a file");
}

fn image_tag(resource: &str) -> String {
    format!(
        "<img data-fullres-src=\"https://graph.microsoft.com/v1.0/me/onenote/resources/{resource}/$value\" data-fullres-src-type=\"image/png\">"
    )
}

/// The resource key the attachment test's image resolves to.
fn image_key() -> String {
    let digest = super::sha2::digest("img1".as_bytes());
    digest
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

// ---------------------------------------------------------------------------
// Duplicate handling
// ---------------------------------------------------------------------------

#[test]
fn duplicate_skip_keeps_the_existing_note_and_reports_it() {
    let transport = simple_transport(
        vec![page_json("p1", "Note", 0)],
        Arc::new(|id| page_content_html(&format!("<p>{id}</p>"))),
    );

    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    let first = vault
        .read_file("OneNote/Work/Projects/Roadmap/Note.md")
        .unwrap();

    let mut options = options_with_token();
    options.duplicates = crate::options::DuplicateHandling::Skip;
    let ctx = ImportContext::new();
    run(&transport, &options, &ctx, &vault).unwrap();
    assert_eq!(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Note.md")
            .unwrap(),
        first,
        "skip leaves the original bytes"
    );
    assert_eq!(ctx.stats().skipped, 1, "{:?}", ctx.log());
}

#[test]
fn a_renamed_attachment_is_embedded_by_the_name_it_was_written_under() {
    // Two different files both called `Document.pdf`: the second lands on
    // a free sibling name, and its embed must point there, not at the
    // first file.
    let mut transport = simple_transport(
        vec![page_json("p1", "Docs", 0)],
        Arc::new(|_id| {
            page_content_html(
                "<object data-attachment=\"Document.pdf\" data=\"https://graph.microsoft.com/v1.0/me/onenote/resources/a/$value\"></object>\
                 <object data-attachment=\"Document.pdf\" data=\"https://graph.microsoft.com/v1.0/me/onenote/resources/b/$value\"></object>",
            )
        }),
    );
    transport.routes.push((
        "/onenote/resources/a/$value".to_string(),
        Answer::Sequence(Mutex::new(vec![bytes_response(200, &[1, 1])])),
    ));
    transport.routes.push((
        "/onenote/resources/b/$value".to_string(),
        Answer::Sequence(Mutex::new(vec![bytes_response(200, &[2, 2])])),
    ));
    let ctx = ImportContext::new();
    let vault = MemoryVaultWriter::new();
    run(&transport, &options_with_token(), &ctx, &vault).unwrap();
    let pdfs: Vec<String> = snapshot_paths(&vault)
        .into_iter()
        .filter(|path| path.ends_with(".pdf"))
        .collect();
    assert_eq!(pdfs.len(), 2, "{pdfs:?}");
    let note = String::from_utf8(
        vault
            .read_file("OneNote/Work/Projects/Roadmap/Docs.md")
            .unwrap(),
    )
    .unwrap();
    for path in &pdfs {
        let name = path.rsplit('/').next().unwrap();
        assert!(note.contains(&format!("![[{name}]]")), "{name}: {note}");
    }
}

// ---------------------------------------------------------------------------
// Registry surface
// ---------------------------------------------------------------------------

#[test]
fn the_importer_registers_with_no_extensions_and_the_default_folder() {
    use crate::formats::{FormatId, FormatImporter};
    let importer = OneNoteImporter;
    assert_eq!(importer.id(), FormatId::OneNote);
    assert!(importer.extensions().is_empty());
    assert_eq!(importer.default_output_folder(), "OneNote");
}

#[test]
fn a_next_link_back_to_the_same_page_stops_the_walk() {
    // A server whose nextLink points at the page just read recursed once
    // per request until the stack overflowed.
    let url = format!("{GRAPH_ROOT}/me/onenote/notebooks");
    let transport = Scripted {
        routes: vec![(
            "/onenote/notebooks".to_string(),
            Answer::Sequence(Mutex::new(vec![json_response(
                200,
                &json!({ "value": [], "@odata.nextLink": url.clone() }),
            )])),
        )],
        requests: Mutex::new(Vec::new()),
    };
    let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
    let error = client
        .fetch_wrapped(None, &url, &mut Vec::new())
        .unwrap_err();
    assert!(error.to_string().contains("did not advance"), "{error}");
    assert_eq!(transport.request_count(), 1);
}

#[test]
fn an_endless_chain_of_section_groups_stops_at_the_depth_cap() {
    // Every group's own collection holds one more group with a fresh URL.
    let transport = Scripted {
        routes: vec![
            (
                "/onenote/notebooks".to_string(),
                Answer::Sequence(Mutex::new(vec![notebooks_answer(json!({
                    "value": [notebook_json(
                        "notebook",
                        "Work",
                        json!([group_json("g0", "G0", json!([]), json!([]))]),
                        json!([]),
                    )]
                }))])),
            ),
            (
                "/onenote/sectionGroups/".to_string(),
                Answer::Dynamic(Arc::new(|request| {
                    let id = request
                        .url
                        .split("/sectionGroups/")
                        .nth(1)
                        .and_then(|rest| rest.split('/').next())
                        .unwrap_or_default();
                    let k: u64 = id.trim_start_matches('g').parse().unwrap_or(0);
                    let next = format!("g{}", k + 1);
                    json_response(
                        200,
                        &json!({ "value": [group_json(&next, &next, json!([]), json!([]))] }),
                    )
                })),
            ),
        ],
        requests: Mutex::new(Vec::new()),
    };
    let handle = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let client = GraphClient::with_time(&transport, "t", Arc::new(|_| {}));
            let ctx = ImportContext::new();
            let notebooks = read_notebooks(&client, &ctx).unwrap();
            let mut depth = 0;
            let mut level = &notebooks[0].groups;
            while let Some(group) = level.first() {
                depth += 1;
                level = &group.groups;
            }
            let capped = ctx.log().iter().any(|e| {
                e.reason
                    .as_deref()
                    .is_some_and(|r| r.contains("levels deep"))
            });
            (depth, capped)
        })
        .unwrap();
    let (depth, capped) = handle.join().expect("no stack overflow");
    assert!(capped, "the cap is reported");
    assert_eq!(depth, MAX_SECTION_GROUP_DEPTH);
}
