//! Hostile-input regression tests for the ENEX XML reader.

use super::*;
use std::time::{Duration, Instant};

#[test]
fn many_ampersands_without_a_semicolon_decode_in_linear_time() {
    // Each `&` used to search the whole rest of the text for `;`, so a
    // run of bare ampersands was quadratic.
    let text = "&".repeat(400_000);
    let started = Instant::now();
    let decoded = decode_entities(&text);
    assert_eq!(decoded.len(), text.len());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn entities_still_decode_after_the_bounded_semicolon_search() {
    assert_eq!(
        decode_entities("&amp;&#x1F600;&#128512;&lt;"),
        "&\u{1F600}\u{1F600}<"
    );
    // A reference longer than any real one stays literal.
    assert_eq!(decode_entities("&#0000000000065;"), "&#0000000000065;");
    // Multibyte text right after a bare `&` keeps its boundaries.
    assert_eq!(decode_entities("&é;&ü"), "&é;&ü");
}

#[test]
fn an_opening_tag_with_a_huge_attribute_count_is_an_error() {
    // Two input bytes per attribute would otherwise expand into a pair of
    // heap strings each, a cheap memory amplifier.
    let doc = format!("<note{}></note>", " a".repeat(100_000));
    let err = parse_wanted(&doc, &["note"]).unwrap_err();
    assert!(err.message.contains("attribute"), "{err}");
}

#[test]
fn a_doctype_with_an_internal_subset_is_skipped() {
    // The internal subset closes with `]>`, not `]]>`; the old terminator
    // rejected the whole document.
    let doc = concat!(
        "<?xml version=\"1.0\"?>",
        "<!DOCTYPE en-export [ <!ENTITY x \"y\"> ]>",
        "<en-export><note><title>T</title></note></en-export>"
    );
    let notes = parse_wanted(doc, &["note"]).expect("parse");
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].child_text("title").as_deref(), Some("T"));
}

#[test]
fn unterminated_markup_is_an_error_not_a_panic() {
    for doc in [
        "<note",
        "<note a=\"x",
        "<note a=",
        "<note/",
        "</note",
        "<!-- x",
        "<![CDATA[ x",
        "<? x",
        "<!DOCTYPE x [",
        "<note>\u{e9}<",
        "<\u{e9}>",
    ] {
        let _ = parse_wanted(doc, &["note"]);
    }
}

#[test]
fn deep_nesting_inside_a_wanted_element_is_bounded() {
    let doc = format!(
        "<note>{}{}</note>",
        "<div>".repeat(10_000),
        "</div>".repeat(10_000)
    );
    assert!(parse_wanted(&doc, &["note"]).is_err());
}

/// `count` small notes, each padded with `filler` empty elements so the
/// whole file crosses budgets that a single note never comes near.
fn many_small_notes(count: usize, filler: usize) -> String {
    let mut doc = String::from("<?xml version=\"1.0\"?>\n<en-export>\n");
    for i in 0..count {
        doc.push_str(&format!("<note><title>N{i}</title>"));
        doc.push_str(&"<x/>".repeat(filler));
        doc.push_str("</note>\n");
    }
    doc.push_str("</en-export>\n");
    doc
}

#[test]
fn a_large_export_of_ordinary_notes_is_not_rejected_whole() {
    // 50k notes of 22 elements each: ~1.1M elements and ~1.2M events in
    // the file, far past the old file-wide caps (200k elements, 1M
    // events) that rejected a real export outright. The budgets bound
    // one note, not the file.
    let doc = many_small_notes(50_000, 20);
    let notes = parse_wanted(&doc, &["note"]).expect("parse");
    assert_eq!(notes.len(), 50_000);
    assert_eq!(notes[49_999].child_text("title").as_deref(), Some("N49999"));
}

#[test]
fn one_note_with_too_many_elements_is_still_rejected() {
    // 250 groups of 1,000 keeps every element under the per-element child
    // cap, so only the per-note element budget can stop it.
    let group = format!("<d>{}</d>", "<x/>".repeat(1_000));
    let doc = format!(
        "<en-export><note><title>ok</title></note><note>{}</note></en-export>",
        group.repeat(250)
    );
    let err = parse_wanted(&doc, &["note"]).unwrap_err();
    assert!(err.message.contains("element budget"), "{err}");
}

#[test]
fn one_note_with_too_many_events_is_still_rejected() {
    // Comments produce no element, only parse work: the event budget is
    // what bounds them.
    let doc = format!(
        "<en-export><note><title>ok</title></note><note>{}</note></en-export>",
        "<!---->".repeat(1_100_000)
    );
    let err = parse_wanted(&doc, &["note"]).unwrap_err();
    assert!(err.message.contains("event budget"), "{err}");
}

#[test]
fn elements_outside_any_wanted_element_are_not_retained() {
    // Siblings of the notes are never emitted, so keeping them under the
    // root would let a file grow memory without bound once the element
    // budget resets per note. The root may hold more of them than the
    // per-element child cap.
    let mut doc = String::from("<en-export>");
    for _ in 0..30 {
        doc.push_str(&"<x/>".repeat(1_000));
        doc.push_str("<note><title>t</title></note>");
    }
    doc.push_str("</en-export>");
    let notes = parse_wanted(&doc, &["note"]).expect("parse");
    assert_eq!(notes.len(), 30);
}

#[test]
fn a_nested_wanted_element_does_not_reset_its_outer_budget() {
    // Each inner `<note/>` is emitted on its own; if that reset the
    // budget, the outer note could retain unbounded `<d>` groups.
    let group = format!("<d>{}</d><note/>", "<x/>".repeat(1_000));
    let doc = format!("<en-export><note>{}</note></en-export>", group.repeat(250));
    let err = parse_wanted(&doc, &["note"]).unwrap_err();
    assert!(err.message.contains("element budget"), "{err}");
}
