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
