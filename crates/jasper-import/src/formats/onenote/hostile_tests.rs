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
