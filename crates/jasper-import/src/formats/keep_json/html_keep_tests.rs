//! Tests for the Keep rich-text DOM preprocessing.
//! (Split from the implementation file to keep both sides readable.)

use super::*;

#[test]
fn plain_paragraph_has_no_formatting() {
    let body = parse_body("<p dir=\"ltr\">Hello <span style=\"font-size:7.2pt\">world</span></p>");
    assert!(!has_keep_formatting(&body));
}

#[test]
fn styled_bold_counts_as_formatting() {
    let body = parse_body("<p><span style=\"font-weight:700\">Bold</span></p>");
    assert!(has_keep_formatting(&body));
}

#[test]
fn a_bare_autolink_is_not_formatting_but_a_named_link_is() {
    let url = "https://example.com/soup";
    let bare = parse_body(&format!("<p><a href=\"{url}\">{url}</a></p>"));
    assert!(!has_keep_formatting(&bare));
    let named = parse_body("<p><a href=\"https://example.com/soup\">Recipe</a></p>");
    assert!(has_keep_formatting(&named));
}

#[test]
fn semantic_elements_count_as_formatting() {
    for html in [
        "<blockquote>Quote</blockquote>",
        "<ul><li>item</li></ul>",
        "<pre><code>x</code></pre>",
        "<h1>Heading</h1>",
        "<img src=\"image.png\">",
    ] {
        let body = parse_body(html);
        assert!(has_keep_formatting(&body), "for {html}");
    }
}

#[test]
fn style_normalization_wraps_once_and_skips_ancestors() {
    let body = parse_body(
        "<p><span style=\"font-weight:700\">a<span style=\"font-weight:700\">b</span></span></p>",
    );
    normalize_keep_formatting(&body);
    assert_eq!(
        serialize_children(&body),
        "<p><span><strong>a<span>b</span></strong></span></p>"
    );
}

#[test]
fn headings_keep_their_semantics_without_wrapping() {
    let body = parse_body("<h1 style=\"font-weight:700\">Heading</h1>");
    normalize_keep_formatting(&body);
    assert_eq!(serialize_children(&body), "<h1>Heading</h1>");
}

#[test]
fn underline_is_marked_not_nested() {
    let body = parse_body("<p><u>a<u>b</u></u></p>");
    unwrap_underlines_with_markers(&body, "[[U]", "[/U]");
    // Only the outer u is unwrapped around markers; the nested one
    // stays an element and its text flows through it (the converter
    // treats `u` as transparent).
    assert_eq!(serialize_children(&body), "<p>[[U]a<u>b</u>[/U]</p>");
}

#[test]
fn styled_underline_wraps_then_marks() {
    let body = parse_body("<p><span style=\"text-decoration:underline\">underlined</span></p>");
    normalize_keep_formatting(&body);
    unwrap_spans(&body);
    unwrap_underlines_with_markers(&body, "[[U]", "[/U]");
    assert_eq!(serialize_children(&body), "<p>[[U]underlined[/U]</p>");
}

#[test]
fn headings_become_paragraphs() {
    let body = parse_body("<h1><span style=\"font-weight:700\">second</span></h1><h2>third</h2>");
    replace_headings_with_paragraphs(&body);
    normalize_keep_formatting(&body);
    unwrap_spans(&body);
    assert_eq!(
        serialize_children(&body),
        "<p><strong>second</strong></p><p>third</p>"
    );
}

#[test]
fn void_elements_serialize_without_close_tags() {
    let body = parse_body("<p><img src=\"image.png\" style=\"font-weight:700\"><br>after</p>");
    normalize_keep_formatting(&body);
    assert_eq!(
        serialize_children(&body),
        "<p><img src=\"image.png\"><br>after</p>"
    );
}

#[test]
fn text_and_attributes_are_escaped_on_serialization() {
    let body = parse_body("<p>a &lt; b &amp; c</p>");
    assert_eq!(serialize_children(&body), "<p>a &lt; b &amp; c</p>");
}

#[test]
fn style_parser_reads_the_three_properties() {
    let parsed = KeepStyle::parse("font-weight:700;font-style:italic;text-decoration:underline");
    assert!(parsed.bold && parsed.italic && parsed.underline && !parsed.struck);
    let struck = KeepStyle::parse("font-weight:bold;text-decoration:line-through");
    assert!(struck.bold && struck.struck && !struck.italic);
    let light = KeepStyle::parse("font-weight:400");
    assert!(!light.bold);
}
