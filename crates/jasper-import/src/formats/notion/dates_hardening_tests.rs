//! Hostile-input regressions for the Notion export date parser: every
//! value here comes from an untrusted `<time>` element or its `datetime`
//! attribute, so none of them may panic.

use super::*;

fn text_value(text: &str) -> NotionDateValue {
    NotionDateValue {
        text: text.into(),
        datetime: None,
        offset: None,
    }
}

#[test]
fn bare_short_number_is_not_a_date_and_does_not_panic() {
    // `numeric_date` used to index the separator byte past the end of a
    // one- or two-digit value.
    let parser = NotionDateParser::new();
    for text in ["1", "12", "7 ", "@12"] {
        assert_eq!(parser.parse(&text_value(text), None), None, "{text}");
        parser.observe_value(&text_value(text));
    }
    assert_eq!(numeric_date("12"), None);
    assert_eq!(numeric_date("1"), None);
}

#[test]
fn iso_offset_with_multibyte_digits_is_rejected_not_sliced() {
    // A four-byte offset that is not four ASCII digits used to be split at
    // byte 2, inside a multibyte character.
    for datetime in ["2024-01-01T10:00+a\u{20ac}", "2024-01-01+\u{e9}\u{e9}"] {
        assert_eq!(parse_iso(datetime), None, "{datetime}");
    }
}

#[test]
fn iso_offset_out_of_range_is_rejected_not_overflowed() {
    // `hours * 3600` overflowed i64 (a debug-build panic) on a huge offset.
    assert_eq!(parse_iso("2024-01-01T10:00+999999999999999999:00"), None);
    assert_eq!(parse_iso("2024-01-01T10:00-99:00"), None);
    // Real offsets still read.
    let clock = parse_iso("2024-01-01T10:00-05:30").unwrap();
    assert_eq!(clock.offset_secs, -(5 * 3600 + 30 * 60));
    let clock = parse_iso("2024-01-01T10:00+0530").unwrap();
    assert_eq!(clock.offset_secs, 5 * 3600 + 30 * 60);
}

#[test]
fn zone_suffix_offset_out_of_range_is_not_an_offset() {
    // `hours * 60` overflowed on `(GMT+<huge>)`, and the offset later fed
    // `offset * 60_000` in `timestamp`.
    let (_, offset) = normalize("March 1, 2024 10:00 (GMT+999999999999999999)");
    assert_eq!(offset, None);
    let (_, offset) = normalize("March 1, 2024 10:00 (GMT+99)");
    assert_eq!(offset, None);
    let parser = NotionDateParser::new();
    let value = NotionDateValue {
        text: "March 1, 2024 10:00".into(),
        datetime: None,
        offset: Some(i64::MAX / 2),
    };
    // A caller-built absurd offset must not overflow either.
    assert_eq!(parser.timestamp(&value, None), None);
    // Real suffixes still read.
    assert_eq!(normalize("1 mars 2024 10:00 (GMT+2)").1, Some(120));
    assert_eq!(normalize("x (UTC-5:30)").1, Some(-330));
}
