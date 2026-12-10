//! Hostile-input tests for the markdown output passes: note bodies come
//! from untrusted exports, so every pass must stay linear and panic-free.

use super::*;
use std::time::{Duration, Instant};

fn assert_fast(started: Instant) {
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn unclosed_wikilink_openers_remap_in_linear_time() {
    // Every `[[` searched to the end of the text for a `]]`: O(n^2).
    let text = "[[".repeat(200_000);
    let started = Instant::now();
    let out = remap_wikilinks(&text, &|_| Some("x".to_string()));
    assert_eq!(out, text);
    assert_fast(started);
}

#[test]
fn wikilinks_after_an_unremapped_one_still_remap() {
    let out = remap_wikilinks("[[keep]] [[old]] [[", &|t| {
        (t == "old").then(|| "new".to_string())
    });
    assert_eq!(out, "[[keep]] [[new]] [[");
}

#[test]
fn a_huge_fence_indent_formats_in_linear_time() {
    // The open fence's indent strings were cloned on every following line:
    // indent length times line count.
    let indent = " ".repeat(1_000_000);
    let text = format!("- item\n{indent}- ```\n{}", "\n".repeat(1_000_000));
    let started = Instant::now();
    let out = format_markdown(&text, "\t");
    assert!(out.starts_with("- item\n"));
    assert_fast(started);
}

#[test]
fn format_markdown_survives_hostile_lines() {
    for text in [
        "",
        "-",
        "\t",
        "1.",
        "99999999999999999999999. x",
        "- ```",
        "- ~~~\n- ~~~",
        "---",
        "---\n---",
        "---\r",
        "* * *",
        "\u{e9}- x",
        "-\u{a0}x",
        "  \u{3000}- x",
        "- x\n\t\t\t\t\t\t\t\t- y",
        "```\n- x\n",
    ] {
        let _ = format_markdown(text, "\t");
        let _ = format_markdown(text, "    ");
        let _ = standardize_markdown(text);
        let _ = escape_line_start(text);
        let _ = markdown_fence_lines(text);
    }
}

#[test]
fn escape_pipes_with_long_backslash_runs() {
    let text = format!("{}|", "\\".repeat(10_001));
    // An odd run already escapes the pipe.
    assert_eq!(escape_pipes(&text), text);
    let text = format!("{}|", "\\".repeat(10_000));
    assert_eq!(escape_pipes(&text), format!("{}\\|", "\\".repeat(10_000)));
}

#[test]
fn next_non_blank_line_at_the_end_is_none() {
    let lines = ["a", "  ", ""];
    assert_eq!(next_non_blank_line(&lines, 1), None);
    assert_eq!(next_non_blank_line(&lines, 3), None);
}
