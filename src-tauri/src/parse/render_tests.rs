//! Sanitizer regression tests for the `data-*` allowlist in
//! [`super::render`], driven through the public `render` so ammonia's
//! attribute filter is exercised on real output.

use crate::parse::render;

#[test]
fn raw_data_attributes_in_note_html_are_stripped() {
    // `data-action` is the live gadget: a click on the rendered element would
    // be dispatched as an app command by the frontend's delegated handler.
    let html = render(
        "<div data-action=\"create-base\">x</div>\n\n<span data-action=\"open-settings\" data-foo=\"bar\">y</span>",
        |_| None,
    );
    assert!(
        !html.contains("data-"),
        "a raw data-* attribute survived sanitization: {html}"
    );
    // The elements and their text stay; only the attributes go.
    assert!(
        html.contains(">x<") && html.contains(">y<"),
        "elements were dropped, not just the attributes: {html}"
    );
}

#[test]
fn allowed_data_attributes_are_tag_scoped() {
    // Each of the four admitted names belongs to ONE tag. Written by hand on
    // any other element it is stripped like every other `data-*`.
    let html = render(
        "<div data-wikilink=\"a\" data-embed=\"b\">1</div>\n\n<a href=\"#\" data-embed=\"d\" data-callout=\"e\">2</a>\n\n<span data-callout=\"f\" data-wikilink=\"g\">3</span>",
        |_| None,
    );
    assert!(
        !html.contains("data-"),
        "a misplaced data-* attribute survived sanitization: {html}"
    );
}

#[test]
fn renderer_emitted_data_attributes_survive() {
    // Unresolved link + embed: the frontend's hover preview and its
    // "create this file" affordance key off these attributes.
    let html = render("[[Missing]] and ![[Gone.png]]", |_| None);
    assert!(html.contains("data-wikilink=\"Missing\""), "{html}");
    assert!(html.contains("data-embed=\"Gone.png\""), "{html}");

    // Callouts: the type drives styling, the fold marker the collapse toggle.
    let callout = render("> [!note] Title\n> Body", |_| None);
    assert!(callout.contains("data-callout=\"note\""), "{callout}");
    let folded = render("> [!note]- Title\n> Body", |_| None);
    assert!(folded.contains("data-callout-fold=\"-\""), "{folded}");
}

#[test]
fn resolved_link_keeps_its_subpath() {
    let html = super::render("[[Note#My Heading]] [[Note#^b1|x]]", |_| {
        Some("N/Note.md".into())
    });
    assert!(html.contains("href=\"N/Note.md#My Heading\""), "{html}");
    assert!(html.contains("href=\"N/Note.md#^b1\""), "{html}");
}
