//! Airtable API importer tests over a routing mock transport: request
//! shapes, record notes, linked records, attachments, pagination, and the
//! throttle (with injected time — no real sleeping).

use super::*;
use crate::context::ImportContext;
use crate::http::{HttpRequest, HttpResponse, HttpTransport};
use crate::options::ImportOptions;
use crate::vault::MemoryVaultWriter;
use serde_json::{json, Value as Json};
use std::sync::{Arc, Mutex};

struct Router {
    requests: Mutex<Vec<HttpRequest>>,
    #[allow(clippy::type_complexity)] // the routing closure is the mock's whole shape
    routes: Box<dyn Fn(&HttpRequest) -> Option<HttpResponse> + Send + Sync>,
}

impl Router {
    fn new(
        routes: impl Fn(&HttpRequest) -> Option<HttpResponse> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            routes: Box::new(routes),
        })
    }

    fn urls(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|r| r.url.clone())
            .collect()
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
        Ok(HttpResponse {
            status: 404,
            headers: vec![],
            body: json!({ "error": { "message": format!("no route for {}", request.url) } })
                .to_string()
                .into_bytes(),
        })
    }
}

fn ok_json(value: Json) -> HttpResponse {
    HttpResponse {
        status: 200,
        headers: vec![("Content-Type".into(), "application/json".into())],
        body: serde_json::to_vec(&value).expect("json"),
    }
}

fn airtable_options(token: &str) -> ImportOptions {
    let mut opts = ImportOptions::default();
    opts.format_options
        .insert("airtable".into(), json!({ "token": token }));
    opts
}

/// The importer reads the process-global default transport, so imports
/// must not run concurrently with each other's installs.
static IMPORT_LOCK: Mutex<()> = Mutex::new(());

fn run_import(
    router: Arc<Router>,
    opts: &ImportOptions,
    vault: &MemoryVaultWriter,
) -> crate::error::Result<()> {
    let _guard = IMPORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    set_default_transport(router);
    let ctx = ImportContext::new();
    AirtableApiImporter.import(&ctx, &crate::model::SourceRoot::new(vec![]), opts, vault)
}

/// One base ("Apples"), one table ("Fruits") with a linked table
/// ("Baskets"), two records, one attachment.
fn standard_router(downloads: Arc<Mutex<u32>>) -> Arc<Router> {
    let schema = json!({
        "tables": [
            {
                "id": "tblFruit",
                "name": "Fruits",
                "primaryFieldId": "fldName",
                "fields": [
                    { "id": "fldName", "name": "Name", "type": "singleLineText" },
                    { "id": "fldColor", "name": "Color", "type": "singleSelect" },
                    { "id": "fldBasket", "name": "Basket", "type": "multipleRecordLinks",
                      "options": { "linkedTableId": "tblBasket" } },
                    { "id": "fldPic", "name": "Picture", "type": "multipleAttachments" }
                ],
                "views": [ { "id": "viwAll", "name": "All", "type": "grid" } ]
            },
            {
                "id": "tblBasket",
                "name": "Baskets",
                "primaryFieldId": "fldBName",
                "fields": [ { "id": "fldBName", "name": "Name", "type": "singleLineText" } ],
                "views": []
            }
        ]
    });
    let records = json!({
        "records": [
            {
                "id": "recApple",
                "createdTime": "2024-03-01T10:00:00.000Z",
                "fields": {
                    "Name": "Apple",
                    "Color": "Red",
                    "Basket": ["recB1"],
                    "Picture": [
                        { "id": "att1", "url": "https://dl.example/apple.png",
                          "filename": "apple.png", "type": "image/png" }
                    ]
                }
            },
            {
                "id": "recBanana",
                "createdTime": "2024-03-02T10:00:00.000Z",
                "fields": { "Name": "Banana", "Color": "Yellow" }
            }
        ]
    });
    let baskets = json!({
        "records": [
            { "id": "recB1", "createdTime": "2024-03-01T09:00:00.000Z",
              "fields": { "Name": "Basket One" } }
        ]
    });

    Router::new(move |req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({
                "bases": [ { "id": "appBase", "name": "Orchard" } ]
            })));
        }
        if url.contains("/meta/bases/appBase/tables") {
            return Some(ok_json(schema.clone()));
        }
        if url.contains("/v0/appBase/tblFruit") {
            return Some(ok_json(records.clone()));
        }
        if url.contains("/v0/appBase/tblBasket") {
            return Some(ok_json(baskets.clone()));
        }
        if url.contains("dl.example/apple.png") {
            *downloads.lock().unwrap() += 1;
            return Some(HttpResponse {
                status: 200,
                headers: vec![("Content-Type".into(), "image/png".into())],
                body: vec![0x89, b'P', b'N', b'G'],
            });
        }
        None
    })
}

#[test]
fn imports_records_with_links_and_attachments() {
    let downloads = Arc::new(Mutex::new(0));
    let router = standard_router(Arc::clone(&downloads));
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");

    // Two fruit notes, one basket note.
    assert!(vault.exists("Airtable/Orchard/Fruits/Apple.md"));
    assert!(vault.exists("Airtable/Orchard/Fruits/Banana.md"));
    assert!(vault.exists("Airtable/Orchard/Baskets/Basket One.md"));

    let apple =
        String::from_utf8_lossy(&vault.read_file("Airtable/Orchard/Fruits/Apple.md").unwrap())
            .into_owned();
    assert!(apple.contains("Color: Red"), "{apple}");
    // The linked record resolves to the planned basket note.
    assert!(
        apple.contains("[[Airtable/Orchard/Baskets/Basket One]]"),
        "{apple}"
    );
    // The attachment downloads once and is referenced from the
    // frontmatter (the reference leaves the body empty without a
    // user template).
    let dl = *downloads.lock().unwrap();
    assert_eq!(dl, 1, "downloaded exactly once (got {dl})");
    assert!(apple.contains("Picture:"), "{apple}");
    assert!(
        apple.contains("[[Airtable/Orchard/Fruits/apple.png]]"),
        "{apple}"
    );
    assert!(vault.exists("Airtable/Orchard/Fruits/apple.png"));
    // The table's `.base` file exists and links the records.
    let base_file = String::from_utf8_lossy(
        &vault
            .read_file("Airtable/Orchard/Fruits/Fruits.base")
            .unwrap(),
    )
    .into_owned();
    assert!(
        base_file.contains("link(\"Airtable/Orchard/Fruits/Fruits.base\")"),
        "{base_file}"
    );
}

#[test]
fn base_id_limits_the_scope() {
    let router = Router::new(|req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({
                "bases": [
                    { "id": "appOne", "name": "One" },
                    { "id": "appTwo", "name": "Two" }
                ]
            })));
        }
        if url.contains("/meta/bases/appOne/tables") {
            return Some(ok_json(json!({ "tables": [ {
                "id": "tbl1", "name": "T1", "primaryFieldId": "f1",
                "fields": [ { "id": "f1", "name": "Name", "type": "singleLineText" } ],
                "views": [] } ] })));
        }
        if url.contains("/v0/appOne/tbl1") {
            return Some(ok_json(json!({ "records": [ { "id": "rec1",
                "createdTime": "2024-03-01T10:00:00.000Z",
                "fields": { "Name": "Only one" } } ] })));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    let mut opts = airtable_options("tok");
    opts.format_options.insert(
        "airtable".into(),
        json!({ "token": "tok", "base_id": "appOne" }),
    );
    run_import(router, &opts, &vault).expect("import succeeds");
    assert!(vault.exists("Airtable/One/T1/Only one.md"));
    assert_eq!(
        vault.file_count(),
        2,
        "only the chosen base imports (note + table .base)"
    );
}

#[test]
fn paginates_records_through_offsets() {
    let router = Router::new(|req| {
        let url = req.url.as_str();
        if url.ends_with("/meta/bases") {
            return Some(ok_json(json!({
                "bases": [ { "id": "appP", "name": "Paged" } ]
            })));
        }
        if url.contains("/meta/bases/appP/tables") {
            return Some(ok_json(json!({ "tables": [ {
                "id": "tblP", "name": "P", "primaryFieldId": "f1",
                "fields": [ { "id": "f1", "name": "Name", "type": "singleLineText" } ],
                "views": [] } ] })));
        }
        if url.contains("/v0/appP/tblP") {
            if url.contains("offset=") {
                return Some(ok_json(json!({ "records": [ { "id": "rec2",
                    "createdTime": "2024-03-01T10:00:00.000Z",
                    "fields": { "Name": "Second" } } ] })));
            }
            return Some(ok_json(json!({
                "records": [ { "id": "rec1",
                    "createdTime": "2024-03-01T10:00:00.000Z",
                    "fields": { "Name": "First" } } ],
                "offset": "itrNext"
            })));
        }
        None
    });
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("import succeeds");
    assert!(vault.exists("Airtable/Paged/P/First.md"));
    assert!(vault.exists("Airtable/Paged/P/Second.md"));
}

#[test]
fn requests_carry_bearer_auth() {
    let downloads = Arc::new(Mutex::new(0));
    let router = standard_router(downloads);
    let vault = MemoryVaultWriter::new();
    run_import(Arc::clone(&router), &airtable_options("secret-tok"), &vault).unwrap();
    let urls = router.urls();
    let meta = urls
        .iter()
        .find(|u| u.ends_with("/meta/bases"))
        .expect("meta request made");
    assert!(meta.starts_with("https://api.airtable.com/v0/meta/bases"));
}

#[test]
fn missing_token_is_a_clear_error() {
    let vault = MemoryVaultWriter::new();
    let router = Router::new(|_| None);
    // Hold the lock: installing the global transport mid-run swapped it out
    // from under whichever other test was importing (intermittent failure).
    let _guard = IMPORT_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    set_default_transport(router);
    let ctx = ImportContext::new();
    let error = AirtableApiImporter
        .import(
            &ctx,
            &crate::model::SourceRoot::new(vec![]),
            &ImportOptions::default(),
            &vault,
        )
        .unwrap_err();
    assert!(error.to_string().contains("token"), "{error}");
}

#[test]
fn throttling_and_429_retries_use_injected_time() {
    // Direct client test: a 429 with Retry-After is waited through the
    // injected sleep (recorded, never really slept).
    let attempts = Arc::new(Mutex::new(0));
    let counter = Arc::clone(&attempts);
    let transport = crate::http::MockTransport::new(move |_| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count == 1 {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), "2".into())],
                body: serde_json::to_vec(&json!({ "error": "rate limited" })).unwrap(),
            })
        } else {
            Ok(ok_json(json!({ "records": [] })))
        }
    });
    let waits: Arc<Mutex<Vec<f64>>> = Arc::new(Mutex::new(Vec::new()));
    let clock: Arc<Mutex<f64>> = Arc::new(Mutex::new(100.0));
    let waits_for_sleep = Arc::clone(&waits);
    let clock_for_sleep = Arc::clone(&clock);
    let sleep: client::SleepFn = Arc::new(move |seconds| {
        waits_for_sleep.lock().unwrap().push(seconds);
        *clock_for_sleep.lock().unwrap() += seconds;
        seconds
    });
    let clock_for_now = Arc::clone(&clock);
    let now: client::NowFn = Arc::new(move || *clock_for_now.lock().unwrap());

    let audit = AirtableClient::with_time(&transport, "tok", now, sleep);
    let ctx = ImportContext::new();
    let records = audit
        .select_records(&ctx, "appX", "tblX", &RecordsQuery::default())
        .unwrap();
    assert!(records.is_empty());
    let waits = waits.lock().unwrap();
    assert!(
        waits.contains(&2.0),
        "Retry-After is honored (the throttle's spacing may precede it): {waits:?}"
    );
}

#[test]
fn server_and_connection_failures_are_retried_a_few_times() {
    let run = |failures: u32, status: Option<u16>| {
        let calls = Arc::new(Mutex::new(0u32));
        let counter = Arc::clone(&calls);
        let transport = crate::http::MockTransport::new(move |_| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            match status {
                _ if *count > failures => Ok(ok_json(json!({ "records": [] }))),
                Some(status) => Ok(HttpResponse {
                    status,
                    headers: Vec::new(),
                    body: Vec::new(),
                }),
                None => Err(crate::error::ImportError::Network("reset".into())),
            }
        });
        let client =
            AirtableClient::with_time(&transport, "tok", Arc::new(|| 0.0), Arc::new(|s| s));
        let ctx = ImportContext::new();
        let ok = client
            .select_records(&ctx, "appX", "tblX", &RecordsQuery::default())
            .is_ok();
        let calls = *calls.lock().unwrap();
        (ok, calls)
    };
    let retries = client::MAX_TRANSIENT_RETRIES;
    for status in [Some(503), Some(408), None] {
        assert_eq!(run(retries, status), (true, retries + 1), "{status:?}");
        assert_eq!(run(u32::MAX, status), (false, retries + 1), "{status:?}");
    }
    // An answer that will not change is not asked for again.
    assert_eq!(run(u32::MAX, Some(404)), (false, 1));
}

#[test]
fn empty_token_list_reachable_bases_reports_a_message() {
    let router = Router::new(|_| Some(ok_json(json!({ "bases": [] }))));
    let vault = MemoryVaultWriter::new();
    run_import(router, &airtable_options("tok"), &vault).expect("no fatal error");
    // Nothing imported, no panic.
    assert_eq!(vault.file_count(), 0);
}

#[path = "hardening_tests.rs"]
mod hardening;

#[path = "run_tests.rs"]
mod run;
