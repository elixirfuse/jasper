//! Hostile-input regression tests for the Samsung Notes importer.

use super::convert::{convert_samsung_note, ConvertOptions};
use super::parse::{SamsungNote, SamsungSpan, SamsungText, SPAN_BOLD, SPAN_ITALIC, SPAN_LINK};

fn note_with(text: Vec<u16>, spans: Vec<SamsungSpan>) -> SamsungNote {
    SamsungNote {
        title: String::new(),
        body: Some(SamsungText {
            text,
            spans,
            paragraphs: Vec::new(),
            objects: Vec::new(),
        }),
        ctime: None,
        mtime: None,
        media: Default::default(),
        drawings: Vec::new(),
        unsupported_pages: 0,
    }
}

fn convert(note: &SamsungNote) -> String {
    let none_image = |_: u32| None;
    let none_drawing = |_: usize| None;
    convert_samsung_note(
        note,
        &ConvertOptions {
            embed_image: &none_image,
            embed_drawing: &none_drawing,
        },
    )
}

#[test]
fn many_spans_over_a_long_text_stay_linear() {
    // ~1 MiB of note record: 50k bold spans (18 bytes each) all covering
    // 100k text units. Applying every span unit by unit was 5 * 10^9
    // updates (minutes in a debug build; a 10 MiB record takes hours).
    let units = 100_000u32;
    let text = vec![b'a' as u16; units as usize];
    let spans = (0..50_000)
        .map(|i| SamsungSpan {
            span_type: SPAN_BOLD,
            start: 0,
            end: units,
            value: (i % 2 == 0) as i64,
            url: None,
        })
        .collect();
    let started = std::time::Instant::now();
    let out = convert(&note_with(text, spans));
    assert!(
        out.starts_with('a') || out.starts_with("**"),
        "{}",
        &out[..10]
    );
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_few_styled_spans_still_apply() {
    let text: Vec<u16> = "plain bold".encode_utf16().collect();
    let spans = vec![SamsungSpan {
        span_type: SPAN_BOLD,
        start: 6,
        end: 10,
        value: 1,
        url: None,
    }];
    assert_eq!(convert(&note_with(text, spans)), "plain **bold**\n");
}

#[test]
fn more_than_65536_distinct_link_urls_do_not_alias() {
    // The URL table index was `as u16`: the 65537th distinct URL wrapped
    // to index 0 and the text linked to the first URL instead.
    let count = 65_537u32;
    let text = vec![b'x' as u16; count as usize];
    let spans = (0..count)
        .map(|i| SamsungSpan {
            span_type: SPAN_LINK,
            start: i,
            end: i + 1,
            value: 0,
            url: Some(format!("https://e.test/{i}")),
        })
        .collect();
    let out = convert(&note_with(text, spans));
    assert!(!out.contains("https://e.test/0)") || out.matches("https://e.test/0)").count() == 1);
    assert!(
        out.contains("https://e.test/65535)"),
        "last in-range url kept"
    );
}

#[test]
fn alternating_styles_inside_one_word_stay_linear() {
    // Units alternate bold and italic inside one long word: each run closes
    // one marker and opens another mid-word, and the mid-word check decoded
    // the whole line prefix each time (O(n^2) on a 200k-unit line).
    let units = 200_000u32;
    let text = vec![b'a' as u16; units as usize];
    let spans = (0..units)
        .map(|i| SamsungSpan {
            span_type: if i % 2 == 0 { SPAN_BOLD } else { SPAN_ITALIC },
            start: i,
            end: i + 1,
            value: 1,
            url: None,
        })
        .collect();
    let started = std::time::Instant::now();
    let out = convert(&note_with(text, spans));
    assert!(out.contains("<i>a</i><b>a</b>"), "{}", &out[..40]);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn a_mid_word_marker_after_an_astral_character_is_html() {
    // The mid-word check reads only the last unit pair before the run; an
    // emoji (a surrogate pair) right before it is not whitespace.
    let text: Vec<u16> = "**x\u{1F600}y z".encode_utf16().skip(2).collect();
    let spans = vec![
        SamsungSpan {
            span_type: SPAN_BOLD,
            start: 0,
            end: 3,
            value: 1,
            url: None,
        },
        SamsungSpan {
            span_type: SPAN_ITALIC,
            start: 3,
            end: 4,
            value: 1,
            url: None,
        },
    ];
    assert_eq!(
        convert(&note_with(text, spans)),
        "**x\u{1F600}**<i>y</i> z\n"
    );
}

#[test]
fn closing_a_marker_keeps_the_whole_trailing_whitespace_run_outside() {
    let text: Vec<u16> = "bold  next".encode_utf16().collect();
    let spans = vec![SamsungSpan {
        span_type: SPAN_BOLD,
        start: 0,
        end: 6,
        value: 1,
        url: None,
    }];
    assert_eq!(convert(&note_with(text, spans)), "**bold**  next\n");
}
