//! Hostile-input regression tests for the Apple Journal importer.

use super::convert::convert_journal_entry;

#[test]
fn deeply_nested_markup_does_not_overflow_the_stack() {
    // html5ever builds any nesting depth iteratively; the DOM walkers here
    // recursed once per level and aborted on ~100k nested elements.
    let depth = 100_000;
    let mut html =
        String::from("<html><body><div class=\"pageHeader\">Sunday, 17 December 2023</div>");
    html.push_str(&"<span>".repeat(depth));
    html.push_str("deep");
    html.push_str(&"</span>".repeat(depth));
    html.push_str("<p class=\"p2\">Body.</p></body></html>");
    let out = convert_journal_entry(&html, true);
    assert!(
        out.contains("date: 2023-12-17") || out.contains("date: \"2023-12-17\""),
        "{out}"
    );
    assert!(out.contains("Body."), "{out}");
}

#[test]
fn nested_paragraphs_and_grid_items_do_not_duplicate_exponentially() {
    let depth = 500;
    let html = format!(
        "<html><body><div class=\"pageHeader\">Sunday, 17 December 2023</div>{}{}x{}{}</body></html>",
        "<p class=\"p2\">".repeat(depth),
        "<div class=\"gridItem\">".repeat(depth),
        "</div>".repeat(depth),
        "</p>".repeat(depth),
    );
    let started = std::time::Instant::now();
    let out = convert_journal_entry(&html, true);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "took {:?}",
        started.elapsed()
    );
    assert!(
        out.len() < 16 * 1024,
        "output blew up to {} bytes",
        out.len()
    );
}
