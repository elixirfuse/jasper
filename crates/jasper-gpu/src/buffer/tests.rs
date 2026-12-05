use super::*;

#[test]
fn line_index_and_multibyte_edits_round_trip() {
    let mut buf = TextBuffer::from_str_checked("alpha\nbeta γ\nomega").unwrap();
    assert_eq!(buf.line_count(), 3);
    assert_eq!(buf.line_str(1), Some("beta γ"));
    assert_eq!(buf.line_of_offset(0), 0);
    assert_eq!(buf.line_of_offset(6), 1);
    assert_eq!(buf.offset_of_line(2), Some(14));

    let delta = buf.apply_edit(6..10, "delta").unwrap();
    assert_eq!(delta.revision, Revision(1));
    assert_eq!(buf.line_str(1), Some("delta γ"));
    assert_eq!(buf.to_text(), "alpha\ndelta γ\nomega");

    assert!(buf.undo().is_some());
    assert_eq!(buf.line_str(1), Some("beta γ"));
    assert!(buf.redo().is_some());
    assert_eq!(buf.line_str(1), Some("delta γ"));
}

#[test]
fn viewport_window_culls_huge_documents_to_visible_slice() {
    let visible = ViewportWindow::visible_line_range(100_000, 24_000.0, 720.0, 24.0, 4);
    assert_eq!(visible, 996..1035);
}

#[test]
fn rejects_oversized_document() {
    let big = "a".repeat(MAX_DOCUMENT_BYTES + 1);
    assert!(matches!(
        TextBuffer::from_str_checked(&big),
        Err(SecurityError::DocumentTooLarge { .. })
    ));
}

#[test]
fn rejects_line_merge_and_multiline_prefix_overflow() {
    let line_a = "a".repeat(200 * 1024);
    let line_b = "b".repeat(200 * 1024);
    let doc = format!("{line_a}\n{line_b}");
    let mut buf = TextBuffer::from_str_checked(&doc).unwrap();
    let nl_pos = line_a.len();
    let err = buf.apply_edit(nl_pos..nl_pos + 1, "").unwrap_err();
    assert!(matches!(err, SecurityError::LineTooLong { line: 0, .. }));
    assert_eq!(buf.to_text(), doc);

    let err_multi = buf
        .apply_edit(nl_pos..nl_pos, &format!("{}\nx", "c".repeat(100 * 1024)))
        .unwrap_err();
    assert!(matches!(
        err_multi,
        SecurityError::LineTooLong { line: 0, .. }
    ));

    let suffix_start = doc.len() - line_b.len();
    let err_suffix = buf
        .apply_edit(
            suffix_start..suffix_start,
            &format!("x\n{}", "d".repeat(100 * 1024)),
        )
        .unwrap_err();
    assert!(matches!(
        err_suffix,
        SecurityError::LineTooLong { line: 2, .. }
    ));
}

#[test]
fn invalid_edit_range_uses_dedicated_error_variant() {
    let mut buf = TextBuffer::from_str_checked("γ").unwrap();
    assert!(matches!(
        buf.apply_edit(1..2, "x"),
        Err(SecurityError::InvalidEditRange(_))
    ));
    assert!(matches!(
        buf.apply_edit(0..99, "x"),
        Err(SecurityError::InvalidEditRange(_))
    ));
}

#[test]
fn undo_history_is_byte_bounded() {
    let chunk = "x".repeat(250 * 1024);
    let mut buf = TextBuffer::new();
    for _ in 0..80 {
        buf.apply_edit(0..buf.len_bytes(), &chunk).unwrap();
        buf.apply_edit(0..buf.len_bytes(), "y").unwrap();
    }
    assert!(buf.undo_bytes <= MAX_HISTORY_BYTES);
    assert!(buf.redo_bytes <= MAX_HISTORY_BYTES);
}

#[test]
fn differential_oracle_matches_flat_string_across_single_and_multiline_edits() {
    let mut buf = TextBuffer::from_str_checked("one\ntwo\nthree\n").unwrap();
    let mut oracle = "one\ntwo\nthree\n".to_string();

    let edits = [
        (4..7, "TWO"),
        (3..4, "\ninserted\n"),
        (0..0, "head\n"),
        (10..15, "mid"),
        (0..4, ""),
    ];

    for (range, rep) in edits {
        let start = range.start.min(oracle.len());
        let end = range.end.min(oracle.len());
        oracle.replace_range(start..end, rep);
        buf.apply_edit(start..end, rep).unwrap();
        assert_eq!(buf.to_text(), oracle);

        let expected_lines: Vec<&str> = oracle.split('\n').collect();
        assert_eq!(buf.line_count(), expected_lines.len());
        for (idx, expected) in expected_lines.iter().enumerate() {
            let clean = expected.strip_suffix('\r').unwrap_or(expected);
            assert_eq!(buf.line_str(idx), Some(clean));
        }
    }

    while buf.undo().is_some() {}
    assert_eq!(buf.to_text(), "one\ntwo\nthree\n");
    while buf.redo().is_some() {}
    assert_eq!(buf.to_text(), oracle);
}

#[test]
fn single_line_edit_in_large_buffer_stays_sub_millisecond() {
    let mut text = String::with_capacity(50_000 * 16);
    for i in 0..50_000 {
        text.push_str(&format!("line {i:05}\n"));
    }
    let mut buf = TextBuffer::from_str_checked(&text).unwrap();
    let mid_offset = buf.offset_of_line(25_000).unwrap();

    let started = std::time::Instant::now();
    for _ in 0..50 {
        buf.apply_edit(mid_offset..mid_offset, "x").unwrap();
    }
    let avg_us = started.elapsed().as_micros() / 50;
    assert!(avg_us < 1_000, "expected <1ms edit, took {avg_us}us");
}
