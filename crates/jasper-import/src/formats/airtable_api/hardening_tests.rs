//! Hostile-server and hostile-schema regressions for the Airtable API
//! importer: answers and formula text are untrusted.

use super::*;

fn timed_client<'a>(
    transport: &'a dyn HttpTransport,
    waits: &Arc<Mutex<Vec<f64>>>,
) -> AirtableClient<'a> {
    let clock: Arc<Mutex<f64>> = Arc::new(Mutex::new(100.0));
    let waits_for_sleep = Arc::clone(waits);
    let clock_for_sleep = Arc::clone(&clock);
    let sleep: client::SleepFn = Arc::new(move |seconds| {
        waits_for_sleep.lock().unwrap().push(seconds);
        *clock_for_sleep.lock().unwrap() += seconds;
        seconds
    });
    let now: client::NowFn = Arc::new(move || *clock.lock().unwrap());
    AirtableClient::with_time(transport, "tok", now, sleep)
}

#[test]
fn records_pagination_that_repeats_its_offset_stops() {
    // A server answering the same `offset` forever looped and kept
    // accumulating records until memory ran out.
    let calls = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&calls);
    let transport = crate::http::MockTransport::new(move |_| {
        let mut count = counter.lock().unwrap();
        *count += 1;
        if *count > 50 {
            return Err(crate::error::ImportError::Network("budget".into()));
        }
        // Alternate two offsets: a cycle, not just an immediate repeat.
        let offset = if *count % 2 == 1 { "a" } else { "b" };
        Ok(ok_json(
            json!({ "records": [{ "id": "rec1" }], "offset": offset }),
        ))
    });
    let waits = Arc::new(Mutex::new(Vec::new()));
    let client = timed_client(&transport, &waits);
    let ctx = ImportContext::new();
    let result = client.select_records(&ctx, "appX", "tblX", &RecordsQuery::default());
    assert!(result.is_err());
    assert!(
        *calls.lock().unwrap() <= 3,
        "calls: {}",
        calls.lock().unwrap()
    );
}

#[test]
fn absurd_retry_after_is_clamped() {
    // `inf` panicked in `Duration::from_secs_f64`; huge values parked the
    // import for years.
    for header in ["inf", "1e300", "99999999"] {
        let attempts = Arc::new(Mutex::new(0));
        let counter = Arc::clone(&attempts);
        let transport = crate::http::MockTransport::new(move |_| {
            let mut count = counter.lock().unwrap();
            *count += 1;
            if *count == 1 {
                Ok(HttpResponse {
                    status: 429,
                    headers: vec![("Retry-After".into(), header.into())],
                    body: b"{}".to_vec(),
                })
            } else {
                Ok(ok_json(json!({ "records": [] })))
            }
        });
        let waits = Arc::new(Mutex::new(Vec::new()));
        let client = timed_client(&transport, &waits);
        let ctx = ImportContext::new();
        client
            .select_records(&ctx, "appX", "tblX", &RecordsQuery::default())
            .unwrap();
        let waits = waits.lock().unwrap();
        assert!(
            waits
                .iter()
                .all(|w| w.is_finite() && *w <= client::MAX_RETRY_AFTER_SECS),
            "{header}: {waits:?}"
        );
    }
}

#[test]
fn formula_equals_after_a_multibyte_operand_does_not_panic() {
    // The `=` -> `==` pass sliced `source[i - 1..]`, which is inside the
    // previous character when it is multibyte.
    let names = std::collections::BTreeMap::new();
    assert_eq!(
        formula::convert_airtable_formula("\u{e9}=1", &names).as_deref(),
        Some("\u{e9}==1")
    );
    assert_eq!(
        formula::convert_airtable_formula("1\u{2260}=2", &names).as_deref(),
        Some("1\u{2260}==2")
    );
}

#[test]
fn oversized_formulas_are_not_converted() {
    // The rewrite rescans the whole formula per call it rewrites; a huge
    // schema formula was quadratic-or-worse. Over the cap it falls back to
    // Airtable's computed value.
    let names = std::collections::BTreeMap::new();
    let huge = "TRUE()+".repeat(30_000) + "1";
    let started = std::time::Instant::now();
    assert_eq!(formula::convert_airtable_formula(&huge, &names), None);
    assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
    // A normal formula still converts.
    assert_eq!(
        formula::convert_airtable_formula("TRUE()", &names).as_deref(),
        Some("true")
    );
}

#[test]
fn huge_field_and_rollup_value_expansions_are_rejected() {
    let mut names = std::collections::BTreeMap::new();
    names.insert("fldHuge".to_string(), "x".repeat(2_000));
    let repeated = "{fldHuge}+".repeat(32) + "1";
    assert_eq!(formula::convert_airtable_formula(&repeated, &names), None);

    names.insert("fldLink".to_string(), "L".repeat(500));
    let rollup_field = model::FieldSchema {
        id: "fldRoll".into(),
        name: "Roll".into(),
        kind: "rollup".into(),
        options: json!({
            "recordLinkFieldId": "fldLink",
            "fieldIdInLinkedTable": "fldHuge",
            "formula": "VALUES+".repeat(16) + "1",
        }),
    };
    let formulas = table_formulas::compute_table_formulas(table_formulas::TableFormulaOptions {
        fields: &[rollup_field],
        primary_field_id: "fldPrimary",
        field_name_by_id: &names,
        property_name_for_field: &|name| name.to_string(),
    });
    assert!(
        !formulas.contains_key("Roll"),
        "expected oversized rollup expansion to be omitted"
    );
}
