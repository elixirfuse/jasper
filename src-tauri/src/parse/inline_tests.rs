//! Rendered-output tests for the Obsidian-syntax passes in `inline.rs`,
//! driven through the public `render` so ammonia's allowlist is exercised.

use crate::parse::render;

fn r(md: &str) -> String {
    render(md, |_| None)
}

#[test]
fn plain_highlight_renders_mark() {
    let html = r("a ==hot== b");
    assert!(html.contains("a <mark>hot</mark> b"), "{html}");
}

#[test]
fn colored_highlights_get_class_and_drop_emoji() {
    for (emoji, name) in [
        ("🔴", "red"),
        ("🟠", "orange"),
        ("🟡", "yellow"),
        ("🟢", "green"),
        ("🔵", "blue"),
        ("🟣", "purple"),
    ] {
        let html = r(&format!("x =={emoji} text== y"));
        assert!(
            html.contains(&format!("<mark class=\"hl-{name}\">text</mark>")),
            "{name}: {html}"
        );
        assert!(!html.contains(emoji), "emoji leaked: {html}");
    }
}

#[test]
fn highlight_spans_inline_formatting() {
    let html = r("==a **b** c==");
    assert!(
        html.contains("<mark>a <strong>b</strong> c</mark>"),
        "{html}"
    );
}

#[test]
fn highlight_inside_code_untouched() {
    let html = r("`==x==` and\n\n```\n==y==\n```\n");
    assert!(!html.contains("<mark"), "{html}");
    assert!(html.contains("<code>==x==</code>"), "{html}");
    assert!(html.contains("==y=="), "{html}");
}

#[test]
fn non_highlight_equals_left_alone() {
    // Spaced comparisons, `===` runs, and unclosed openers stay literal.
    for md in [
        "if a == b and c == d",
        "x === y === z",
        "==open only",
        "== spaced ==",
    ] {
        let html = r(md);
        assert!(!html.contains("<mark"), "{md}: {html}");
    }
}

#[test]
fn highlight_does_not_pair_across_nesting() {
    // Opener outside the emphasis, closer inside: must not emit mis-nested tags.
    let html = r("==a *b== c*");
    assert!(!html.contains("<mark"), "{html}");
}

#[test]
fn callout_renders_title_content_and_dir_auto() {
    let html = r("> [!warning] Be careful\n> Body text\n");
    assert!(
        html.contains("<div class=\"callout\" data-callout=\"warning\">"),
        "{html}"
    );
    assert!(
        html.contains("<div class=\"callout-title\" dir=\"auto\">"),
        "{html}"
    );
    assert!(html.contains("Be careful"), "{html}");
    assert!(
        html.contains("<div class=\"callout-content\" dir=\"auto\">"),
        "{html}"
    );
    assert!(html.contains("<p>Body text</p>"), "{html}");
    assert!(!html.contains("<blockquote"), "{html}");
    assert!(!html.contains("[!warning]"), "{html}");
}

#[test]
fn callout_default_title_fold_and_nesting() {
    let html = r("> [!NOTE]-\n> > [!tip]\n> > inner\n");
    assert!(
        html.contains("data-callout=\"note\" data-callout-fold=\"-\""),
        "{html}"
    );
    assert!(html.contains(">Note</div>"), "{html}");
    assert!(html.contains("data-callout=\"tip\""), "{html}");
    assert!(html.contains(">Tip</div>"), "{html}");
}

#[test]
fn callout_fold_state_is_rendered_as_classes() {
    // `-` starts collapsed, `+` starts open, both foldable; no marker is
    // neither (Obsidian's `is-collapsible` / `is-collapsed`).
    let folded = r("> [!warning]- Folded\n> hidden\n");
    assert!(
        folded.contains(
            "<div class=\"callout is-collapsible is-collapsed\" data-callout=\"warning\""
        ),
        "{folded}"
    );
    let open = r("> [!tip]+ Open\n> shown\n");
    assert!(
        open.contains("<div class=\"callout is-collapsible\" data-callout=\"tip\""),
        "{open}"
    );
    let plain = r("> [!note] Plain\n> body\n");
    assert!(
        plain.contains("<div class=\"callout\" data-callout=\"note\">"),
        "{plain}"
    );
}

#[test]
fn callout_rejects_unsafe_type_and_plain_quotes_stay() {
    let html = r("> [!a\"b] x\n");
    assert!(html.contains("<blockquote"), "{html}");
    assert!(!html.contains("data-callout"), "{html}");
    let html = r("> just a quote\n");
    assert!(html.contains("<blockquote>"), "{html}");
}

#[test]
fn footnote_ref_is_bracketless_pill_with_working_anchors() {
    let html = r("Claim[^src] again[^src].\n\n[^src]: The source.\n");
    // ammonia appends `rel` to every <a>; assert the parts that matter.
    assert!(
        html.contains(
            "<sup class=\"footnote-ref\" id=\"user-content-fnref-1\">\
             <a href=\"#user-content-fn-1\" class=\"footnote-link\""
        ),
        "{html}"
    );
    assert!(html.contains(">1</a></sup>"), "{html}");
    // Second ref to the same note gets a unique id.
    assert!(html.contains("id=\"user-content-fnref-1-2\""), "{html}");
    assert!(!html.contains("[1]"), "{html}");
    assert!(
        html.contains("class=\"footnote-definition\" id=\"user-content-fn-1\""),
        "{html}"
    );
    assert!(
        html.contains("href=\"#user-content-fnref-1\" class=\"footnote-backref\""),
        "{html}"
    );
}

#[test]
fn raw_html_ids_are_prefixed() {
    let html = r("<div id=\"state\">x</div>\n");
    assert!(html.contains("id=\"user-content-state\""), "{html}");
}

#[test]
fn footnote_definitions_move_to_the_end_in_number_order() {
    // Obsidian collects the definitions after the last block, whatever
    // their position in the source, numbered by first reference.
    let html = r(
        "A[^b] B[^a].\n\n[^a]: Second note.\n\nMiddle.\n\n> [^b]: First note.\n\n## Later\n\nEnd text.\n",
    );
    let at = |s: &str| html.find(s).unwrap_or_else(|| panic!("no `{s}`: {html}"));
    assert!(at("End text.") < at("First note."), "{html}");
    assert!(at("First note.") < at("Second note."), "{html}");
    assert!(at("Middle.") < at("Later</h2>"), "{html}");
    // The blockquote that held a definition still opens and closes.
    assert_eq!(
        html.matches("<blockquote").count(),
        html.matches("</blockquote>").count(),
        "{html}"
    );
}
