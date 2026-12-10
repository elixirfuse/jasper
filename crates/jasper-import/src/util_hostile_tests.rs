//! Edge cases for file-name sanitization and frontmatter splitting: names
//! come straight from imported note titles, so every rule must still hold
//! after the other rules have run.

use super::*;

#[test]
fn removing_link_characters_cannot_expose_a_reserved_name() {
    // The reserved-name check ran before `[ ] # | ^` were dropped, so the
    // drop itself could produce `con`, which Windows refuses (`con.md`).
    for name in ["con#", "NUL|", "aux[]", "com1^", "lpt9#.txt", "[prn]"] {
        assert_eq!(sanitize_file_name(name, ""), "Untitled", "for {name:?}");
    }
    // Leading-dot stripping runs last and can expose one too.
    assert_eq!(sanitize_file_name(".con", ""), "Untitled");
    assert_eq!(sanitize_file_name(". aux.txt", ""), "Untitled");
}

#[test]
fn removing_link_characters_cannot_leave_a_trailing_dot_or_space() {
    // Windows silently strips these, so the written file would not match
    // the planned path (or collide with a sibling).
    assert_eq!(sanitize_file_name("Notes.#", ""), "Notes");
    assert_eq!(sanitize_file_name("Notes. [x]", ""), "Notes. x");
    assert_eq!(sanitize_file_name("Notes .|", ""), "Notes");
    assert_eq!(sanitize_file_name("v1.0.^", ""), "v1.0");
    assert_eq!(sanitize_file_name("Notes?.", ""), "Notes");
}

#[test]
fn sanitized_names_never_hold_refused_characters() {
    let hostile = [
        "a\u{0}b",
        "a\u{7f}b",
        "a\u{85}b",
        "a\u{9f}b",
        "\u{feff}",
        "\t\n\r",
        "../..",
        "..\\..",
        "a/b\\c",
        "\u{1F642}.",
        "x".repeat(10_000).as_str().to_owned().leak(),
        "é".repeat(500).as_str().to_owned().leak(),
    ];
    for name in hostile {
        for windows in [false, true] {
            let out = sanitize_file_name_for(name, "", windows);
            assert!(!out.is_empty(), "{name:?}");
            assert!(out.len() <= 240, "{name:?} gave {} bytes", out.len());
            assert!(
                !out.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']),
                "{name:?} gave {out:?}"
            );
            // The reference's control range: C0 and C1 (DEL is a legal
            // file-name character everywhere and is kept).
            let refused = |c: char| (c as u32) <= 0x1f || (0x80..=0x9f).contains(&(c as u32));
            assert!(!out.chars().any(refused), "{name:?} gave {out:?}");
            assert!(!out.ends_with(['.', ' ']), "{name:?} gave {out:?}");
            assert!(!out.starts_with('.'), "{name:?} gave {out:?}");
            assert!(!is_windows_reserved(&out), "{name:?} gave {out:?}");
        }
    }
}

#[test]
fn reserved_name_detection_edge_cases() {
    assert!(is_windows_reserved("con"));
    assert!(is_windows_reserved("CON.tar.gz"));
    assert!(is_windows_reserved("com0"));
    assert!(!is_windows_reserved("com"));
    assert!(!is_windows_reserved("com10"));
    assert!(!is_windows_reserved("conx"));
    assert!(!is_windows_reserved("co"));
    // A multibyte character straddling the stem boundary must not panic.
    assert!(!is_windows_reserved("co\u{e9}"));
    assert!(!is_windows_reserved("\u{e9}\u{e9}"));
}

#[test]
fn frontmatter_block_edge_cases() {
    // Unterminated block: not frontmatter.
    assert_eq!(parse_front_matter_block("---\ntitle: a\nbody"), None);
    // Multibyte content right before the closing delimiter.
    let (map, body) = parse_front_matter_block("---\nt: \u{1F642}\n---\n\u{e9}").unwrap();
    assert_eq!(map["t"], "\u{1F642}");
    assert_eq!(body, "\u{e9}");
    // A closing delimiter at the very end, with no body.
    let (map, body) = parse_front_matter_block("---\nt: x\n---").unwrap();
    assert_eq!(map["t"], "x");
    assert_eq!(body, "");
}

#[test]
fn available_file_name_gives_up_deterministically() {
    // Every candidate taken: bounded, and falls back to the input.
    assert_eq!(available_file_name("N.md", |_| true), "N.md");
}

#[test]
fn extension_sniffing_on_short_inputs_does_not_panic() {
    for len in 0..16 {
        let _ = extension_from_bytes(&vec![0u8; len]);
        let _ = extension_from_bytes(&b"RIFF\0\0\0\0WEBPxxxx"[..len.min(16)]);
        let _ = extension_from_bytes(&b"\0\0\0\0ftypheic"[..len.min(12)]);
    }
    // A non-UTF-8 brand is not a crash either.
    assert_eq!(
        extension_from_bytes(b"\0\0\0\0ftyp\xff\xfe\xfd\xfc"),
        Some("mp4")
    );
}
