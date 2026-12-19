//! Hostile-server regressions: the Notion API answers are untrusted, so a
//! pagination cursor that never advances, an absurd `Retry-After`, or an
//! oversized formula must not hang or grow without bound. Block graph
//! cycles and depth live in `block_graph_tests.rs`.

use super::*;

/// A transport that answers every call with `respond(call_number)` and
/// fails hard past `limit` calls, so a non-terminating loop shows up as a
/// call count instead of a hung test.
fn counting(
    limit: u32,
    respond: impl Fn(u32) -> Json + Send + Sync + 'static,
) -> (MockTransport, Arc<Mutex<u32>>) {
    let calls = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&calls);
    let transport = MockTransport::new(move |_req| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count > limit {
            return Err(ImportError::Network("test call budget exhausted".into()));
        }
        Ok(ok_json(respond(*count)))
    });
    (transport, calls)
}

#[test]
fn search_pagination_that_repeats_its_cursor_stops() {
    let (transport, calls) = counting(50, |_| {
        list_page(vec![workspace_page("p1", "One")], true, Some("same"))
    });
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let mut out = Vec::new();
    let result = client.search_all(&ctx, &mut out);
    assert!(result.is_err(), "a stuck cursor is an error");
    assert!(
        *calls.lock().unwrap() <= 3,
        "calls: {}",
        calls.lock().unwrap()
    );
    assert!(out.len() <= 2, "results kept growing: {}", out.len());
}

#[test]
fn block_children_pagination_with_more_but_no_cursor_stops() {
    // `has_more: true` with a null cursor used to restart from page one
    // forever.
    let (transport, calls) = counting(50, |_| list_page(vec![], true, None));
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let mut out = Vec::new();
    assert!(client.block_children_all(&ctx, "b1", &mut out).is_err());
    assert_eq!(*calls.lock().unwrap(), 1);
}

#[test]
fn data_source_pagination_cycle_stops() {
    // A -> B -> A -> ... never repeats the immediately previous cursor.
    let (transport, calls) = counting(50, |n| {
        let next = if n % 2 == 1 { "a" } else { "b" };
        list_page(vec![], true, Some(next))
    });
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let mut out = Vec::new();
    assert!(client.query_data_source_all(&ctx, "ds", &mut out).is_err());
    assert!(
        *calls.lock().unwrap() <= 3,
        "calls: {}",
        calls.lock().unwrap()
    );
}

#[test]
fn pagination_that_advances_still_reads_every_page() {
    let (transport, calls) = counting(50, |n| {
        if n < 4 {
            list_page(
                vec![workspace_page(&format!("p{n}"), "x")],
                true,
                Some(&format!("c{n}")),
            )
        } else {
            list_page(vec![workspace_page("last", "x")], false, None)
        }
    });
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let mut out = Vec::new();
    client.search_all(&ctx, &mut out).unwrap();
    assert_eq!(out.len(), 4);
    assert_eq!(*calls.lock().unwrap(), 4);
}

fn throttled_then_ok(retry_after: &'static str) -> MockTransport {
    let calls = Arc::new(Mutex::new(0));
    MockTransport::new(move |_req| {
        let mut count = calls.lock().unwrap();
        *count += 1;
        if *count == 1 {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), retry_after.into())],
                body: serde_json::to_vec(&json!({
                    "object": "error", "status": 429,
                    "code": "rate_limited", "message": "Slow down"
                }))
                .expect("json"),
            })
        } else {
            Ok(ok_json(json!({ "ok": true })))
        }
    })
}

#[test]
fn absurd_retry_after_is_clamped() {
    // `inf` parses as f64 infinity and `Duration::from_secs_f64` panics on
    // it; a finite but huge value parked the importer for decades.
    for header in ["inf", "infinity", "1e300", "99999999"] {
        let transport = throttled_then_ok(header);
        let (waits, clock) = time_hooks();
        let client = client_with_time(&transport, &waits, &clock);
        let ctx = ImportContext::new();
        client.get(&ctx, "/pages/p1").unwrap();
        let waits = waits.lock().unwrap();
        assert!(
            waits
                .iter()
                .all(|w| w.is_finite() && *w <= client::MAX_RETRY_AFTER_SECS * 2.0 + 1.0),
            "{header}: {waits:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Formula conversion on untrusted schema text
// ---------------------------------------------------------------------------

#[test]
fn oversized_formulas_are_not_converted() {
    // `stash_parse_dates` rescans the whole formula per call and every
    // scan matches parens per call: cubic in the formula length.
    let huge = "parseDate(\"2024-01-01\") + ".repeat(5_000) + "1";
    let started = std::time::Instant::now();
    assert_eq!(formula::convert(&huge, None), None);
    assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
    assert_eq!(
        formula::convert("year(parseDate(\"2024-11-03\"))", None).as_deref(),
        Some("(date(\"2024-11-03\")).year")
    );
}

#[test]
fn views_pagination_that_repeats_its_cursor_stops() {
    let (transport, calls) = counting(250, |_| list_page(vec![], true, Some("same")));
    let (waits, clock) = time_hooks();
    let client = client_with_time(&transport, &waits, &clock);
    let ctx = ImportContext::new();
    let views = database::retrieve_database_views(&client, &ctx, "db1", "ds1");
    assert!(views.is_empty());
    assert!(
        *calls.lock().unwrap() <= 3,
        "calls: {}",
        calls.lock().unwrap()
    );
}
