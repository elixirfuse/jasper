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
