use super::*;

// ── reject mode (moved verbatim from src-tauri/src/themes.rs) ──

#[test]
fn remote_reference_detection() {
    assert!(contains_remote_reference(
        "body{background:url(https://evil.example/x.png)}"
    ));
    assert!(contains_remote_reference(
        "body{background:url( 'http://evil/x' )}"
    ));
    assert!(contains_remote_reference(
        "a{cursor:url(//evil/x.cur),auto}"
    ));
    assert!(contains_remote_reference(
        "@import url('https://evil/x.css');"
    ));
    assert!(contains_remote_reference("@IMPORT 'x.css';"));
    assert!(contains_remote_reference(
        "div{background:URL(HTTPS://EVIL/x)}"
    ));
    assert!(!contains_remote_reference("body{background:url(bg.png)}"));
    assert!(!contains_remote_reference(
        "body{background:url('./img/bg.png')}"
    ));
    assert!(!contains_remote_reference(
        "body{background:url(data:image/png;base64,AAAA)}"
    ));
    assert!(!contains_remote_reference(
        "body{background:url(jasper-vault://x)}"
    ));
    assert!(!contains_remote_reference("body{color:var(--text-normal)}"));
}

#[test]
fn remote_reference_detection_survives_comment_and_escape_tricks() {
    assert!(contains_remote_reference(
        "@\\69mport 'https://evil/x.css';"
    ));
    assert!(contains_remote_reference(
        "a{background:url(/*x*/https://evil/x)}"
    ));
    assert!(contains_remote_reference(
        "a{background:u\\72l(https://evil/x)}"
    ));
    assert!(!contains_remote_reference("/* @import 'x' */ a{color:red}"));
}

// ── rewrite mode (parity with the former plugins.js scrub, plus fixes) ──

#[test]
fn import_rules_are_replaced() {
    assert_eq!(
        sanitize_css("@import url('https://evil/x.css');a{color:red}"),
        format!("{IMPORT_MARKER}a{{color:red}}")
    );
    // EOF-terminated and case-insensitive.
    assert_eq!(sanitize_css("@IMPORT 'x.css'"), IMPORT_MARKER);
    // Escaped and comment-hidden forms.
    assert!(!sanitize_css("@\\69mport 'x';").contains("import '"));
    assert!(!sanitize_css("@im/**/port 'x';")
        .to_lowercase()
        .contains("@import 'x'"));
    // Not a word boundary: left alone.
    assert_eq!(sanitize_css("@importance{}"), "@importance{}");
}

#[test]
fn remote_urls_are_neutralized() {
    for css in [
        "a{background:url(https://evil/x.png)}",
        "a{background:url( \"http://evil/x\" )}",
        "a{background:URL(//evil/x)}",
        "a{background:url(ftp://evil/x)}",
        "a{background:url(javascript:alert(1))}",
        "a{background:u\\72l(https://evil/x)}",
        "a{background:url(/*x*/https://evil/x)}",
    ] {
        let out = sanitize_css(css);
        assert!(!out.to_lowercase().contains("evil"), "{css} -> {out}");
        assert!(!out.contains("alert"), "{css} -> {out}");
        assert!(out.contains("url('')"), "{css} -> {out}");
    }
}

#[test]
fn local_urls_are_kept() {
    for css in [
        "a{background:url(bg.png)}",
        "a{background:url('./img/bg.png')}",
        "a{background:url(data:image/png;base64,AAAA)}",
        "a{background:url(jasper-vault://tok/x.png)}",
        "a{mask:url(#m)}",
        "a{background:url()}",
    ] {
        assert_eq!(sanitize_css(css), css);
    }
}

#[test]
fn closes_the_js_regex_holes() {
    // Mismatched quotes defeated the JS regex and left the URL intact.
    let out = sanitize_css("a{background:url(\"https://evil/x'y\")}");
    assert!(!out.contains("evil"), "{out}");
    // Browsers strip tab/newline inside URLs.
    let out = sanitize_css("a{background:url('ht\ntps://evil/x')}");
    assert!(!out.contains("evil"), "{out}");
    // Backslashes act as slashes: protocol-relative in disguise.
    let out = sanitize_css("a{background:url('\\\\\\\\evil/x')}");
    assert!(!out.contains("evil"), "{out}");
    // Unterminated url( errs safe.
    let out = sanitize_css("a{background:url(https://evil/x");
    assert!(!out.contains("evil"), "{out}");
}

#[test]
fn image_set_strings_are_neutralized() {
    let out = sanitize_css("a{background:image-set('https://evil/a.png' 1x, 'local.png' 2x)}");
    assert_eq!(out, "a{background:image-set('' 1x, 'local.png' 2x)}");
    let out = sanitize_css("a{background:-webkit-image-set(\"//evil/a\" 1x)}");
    assert_eq!(out, "a{background:-webkit-image-set(\"\" 1x)}");
}

#[test]
fn non_letter_escapes_are_preserved_in_rewrite_mode() {
    let css = "a::before{content:\"a\\\"b\"}";
    assert_eq!(sanitize_css(css), css);
}

#[test]
fn multibyte_input_is_safe() {
    let css = "a::before{content:'日本語 🎉'}b{background:url('https://évil/x')}";
    let out = sanitize_css(css);
    assert!(out.contains("日本語 🎉"));
    assert!(!out.contains("évil"));
}

/// Audit L8 (2026-12-13): forms the literal `url(`-only scan missed. The CSP
/// still blocks the load; the guard exists so a CSP regression is not silent.
#[test]
fn remote_reference_detection_covers_image_set_and_url_parser_quirks() {
    for css in [
        // A bare string target in image-set, no url().
        "a{background:image-set(\"https://evil/x.png\" 1x)}",
        "a{background:-webkit-image-set('local.png' 1x, 'https://evil/x.png' 2x)}",
        // A leading C0 control (CSS escape `\1 `): the URL parser strips it.
        "a{background:url(\\1 https://evil/x.png)}",
        "a{background:url('\\1 //evil/x.png')}",
        // An escaped colon is still a colon.
        "a{background:url(https\\:/evil/x.png)}",
        // `\` is `/` to the URL parser, and tab/newline vanish inside it.
        "a{background:url('\\\\\\\\evil/x.png')}",
        "a{background:url('ht\\9 tps://evil/x.png')}",
        // Any other scheme the CSP might one day allow.
        "a{background:url(ftp://evil/x.png)}",
    ] {
        assert!(contains_remote_reference(css), "{css}");
    }
    for css in [
        "a{background:image-set('a.png' 1x, \"b.png\" 2x)}",
        "a{background:url(asset://localhost/x.png)}",
        "a{background:url(#frag)}",
        "a{content:'https://example.com is just text'}",
    ] {
        assert!(!contains_remote_reference(css), "{css}");
    }
}

#[test]
fn plugin_css_sanitizer_strips_a_control_char_prefixed_url() {
    let out = sanitize_css("a{background:url(\\1 https://evil/x.png)}");
    assert!(!out.contains("evil"), "{out}");
}

/// `src/tests/css-guard-cases.txt` as (input, expected output) pairs.
fn shared_cases() -> Vec<(String, String)> {
    let expand = |s: &str| s.replace("<LF>", "\n").replace("<M>", IMPORT_MARKER);
    include_str!("../../../../src/tests/css-guard-cases.txt")
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| match line.split_once(' ') {
            Some(("keep", css)) => (expand(css), expand(css)),
            Some(("drop", rest)) => {
                let (input, output) = rest.split_once(" => ").expect(line);
                (expand(input), expand(output))
            }
            _ => panic!("unreadable case: {line}"),
        })
        .collect()
}

#[test]
fn shared_cases_come_out_as_written() {
    for (input, output) in shared_cases() {
        assert_eq!(sanitize_css(&input), output, "input: {input}");
        // The JS layer runs the same pass again on this output.
        assert_eq!(sanitize_css(&output), output, "second pass over: {output}");
    }
}

/// The theme guard uses the same pass, so nothing it would replace gets through.
#[test]
fn a_theme_with_anything_the_sanitizer_replaces_is_refused() {
    for (input, output) in shared_cases() {
        if input != output {
            assert!(contains_remote_reference(&input), "{input}");
        }
    }
}

#[test]
fn css_sanitizer_linear_time() {
    // Each pattern restarts a search that could run to the end of the file.
    for unit in [
        "url(/*",
        "@import ",
        "url('a\n",
        "image-set(",
        "\"\\\n",
        "/*",
    ] {
        let css = unit.repeat(400_000);
        let start = std::time::Instant::now();
        let _ = sanitize_css(&css);
        assert!(start.elapsed().as_secs() < 5, "{unit:?}");
    }
}
