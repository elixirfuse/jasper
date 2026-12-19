//! Hostile-input regression tests for the Graph-API OneNote importer's
//! page and InkML conversion.

use super::convert::{convert_page_tags, page_to_markdown, parse_page};
use super::ink::inkml_to_svg;
use std::time::{Duration, Instant};

#[test]
fn deeply_nested_page_html_converts_without_overflowing_the_stack() {
    // 50k nested spans used to abort the process inside the recursive
    // DOM passes. Run on a small explicit stack so the test proves the
    // walk depth is bounded, not that the default stack happens to fit.
    let depth = 50_000;
    let html = format!(
        "<html><body><p>kept</p>{}deep{}</body></html>",
        "<span>".repeat(depth),
        "</span>".repeat(depth)
    );
    let markdown = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(move || {
            let tagged = convert_page_tags(&html);
            let page = parse_page(&tagged);
            page_to_markdown(&page.root)
        })
        .unwrap()
        .join()
        .expect("conversion must not panic");
    assert!(markdown.contains("kept"), "{markdown}");
}

#[test]
fn ordinary_nesting_is_not_pruned() {
    let html =
        "<html><body><div><ul><li><p><span><b>inner</b></span></p></li></ul></div></body></html>";
    let tagged = convert_page_tags(html);
    let page = parse_page(&tagged);
    assert!(page_to_markdown(&page.root).contains("inner"));
}

#[test]
fn unmatched_inkml_close_tags_scan_in_linear_time() {
    let n = 60_000;
    let doc = format!("<ink>{}{}</ink>", "<a>".repeat(n), "</b>".repeat(n));
    let started = Instant::now();
    let _ = inkml_to_svg(&doc);
    // Quadratic, this took well over ten seconds even in release.
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn self_closing_tag_inside_a_trace_does_not_leak_its_bracket() {
    // The leaked '>' turned "2" into "2>", which failed to parse and
    // dropped the first point.
    let svg = inkml_to_svg("<ink><trace>1 2<x/>,3 4,5 6</trace></ink>").unwrap();
    assert_eq!(svg.matches(" L ").count(), 2, "{svg}");
}

#[test]
fn absurd_retry_after_is_clamped_and_does_not_panic() {
    use super::client::{GraphClient, SleepFn};
    use crate::context::ImportContext;
    use crate::http::{HttpResponse, MockTransport};
    use std::sync::{Arc, Mutex};

    let waits = Arc::new(Mutex::new(Vec::new()));
    let waits_cb = Arc::clone(&waits);
    let sleep: SleepFn = Arc::new(move |s| waits_cb.lock().unwrap().push(s));
    let attempts = Arc::new(Mutex::new(0u32));
    let counter = Arc::clone(&attempts);
    let transport = MockTransport::new(move |_| {
        let mut n = counter.lock().unwrap();
        *n += 1;
        if *n == 1 {
            Ok(HttpResponse {
                status: 429,
                headers: vec![("Retry-After".into(), "inf".into())],
                body: b"{}".to_vec(),
            })
        } else {
            Ok(HttpResponse {
                status: 200,
                headers: vec![],
                body: b"ok".to_vec(),
            })
        }
    });
    let client = GraphClient::with_time(&transport, "tok", sleep);
    let ctx = ImportContext::new();
    let _ = client
        .send(
            Some(&ctx),
            "https://graph.microsoft.com/v1.0/me/onenote/notebooks",
        )
        .unwrap();
    let waits = waits.lock().unwrap();
    assert_eq!(waits.len(), 1);
    assert!(waits[0].is_finite() && waits[0] <= 60.0, "{waits:?}");
}

#[test]
fn broken_percent_escape_empty_boundary_and_many_open_objects_are_safe() {
    assert!(!super::convert::resource_id(
        "https://graph.microsoft.com/v1.0/me/onenote/resources/%a\u{e9}/$value"
    )
    .is_empty());
    assert!(super::convert::convert_format("\nfoo").is_err());

    let started = Instant::now();
    let _ = parse_page(&"<object ".repeat(50_000));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn unbounded_pagination_and_section_group_fanout_stop_at_caps() {
    use super::client::{GraphClient, SleepFn};
    use crate::context::ImportContext;
    use crate::http::{HttpResponse, MockTransport};
    use std::sync::{Arc, Mutex};

    let sleep: SleepFn = Arc::new(|_| {});
    let page_num = Arc::new(Mutex::new(0usize));
    let counter = Arc::clone(&page_num);
    let transport = MockTransport::new(move |_| {
        let mut n = counter.lock().unwrap();
        *n += 1;
        let body =
            format!(r#"{{"value":[],"@odata.nextLink":"https://graph.microsoft.com/v1.0/p/{n}"}}"#);
        Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: body.into_bytes(),
        })
    });
    let client = GraphClient::with_time(&transport, "tok", sleep.clone());
    let ctx = ImportContext::new();
    let mut out = Vec::new();
    let err = client
        .fetch_wrapped(Some(&ctx), "https://graph.microsoft.com/v1.0/p/0", &mut out)
        .unwrap_err();
    assert!(err.to_string().contains("maximum page limit"), "{err}");

    let group_id = Arc::new(Mutex::new(0usize));
    let gc = Arc::clone(&group_id);
    let fanout = MockTransport::new(move |_| {
        let mut id = gc.lock().unwrap();
        let a = *id + 1;
        let b = *id + 2;
        *id += 2;
        let body = format!(
            r#"{{"value":[
                {{"displayName":"g{a}","sectionGroupsUrl":"https://graph.microsoft.com/v1.0/g/{a}","sections":[]}},
                {{"displayName":"g{b}","sectionGroupsUrl":"https://graph.microsoft.com/v1.0/g/{b}","sections":[]}}
            ]}}"#
        );
        Ok(HttpResponse {
            status: 200,
            headers: vec![],
            body: body.into_bytes(),
        })
    });
    let client = GraphClient::with_time(&fanout, "tok", sleep);
    let ctx = ImportContext::new();
    let mut root = super::SectionGroup {
        name: "root".into(),
        groups_url: "https://graph.microsoft.com/v1.0/g/0".into(),
        groups: vec![],
        sections: vec![],
    };
    let mut total = 0usize;
    super::fetch_nested_section_groups(&client, &ctx, &mut root, 0, &mut total).unwrap();
    assert!(
        total > 5_000 && total < 5_100,
        "unexpected total_groups={total}"
    );
    assert!(ctx.stats().failed >= 1, "{:?}", ctx.log());
}
