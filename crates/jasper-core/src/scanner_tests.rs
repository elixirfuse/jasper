//! Tests for the shared code-skip scanner in `scanner.rs` / `scanner_code.rs`.

use super::*;

fn collect(s: &str) -> (Vec<String>, Vec<String>) {
    let (mut links, mut tags) = (Vec::new(), Vec::new());
    scan(s, |span| match span {
        Span::Link(l) => links.push(l.inner.to_string()),
        Span::Tag { name, .. } => tags.push(name.to_string()),
        Span::Text(_) => {}
    });
    (links, tags)
}

#[test]
fn fences_skip_links_and_unclosed_fence_is_plain_text() {
    assert_eq!(
        collect("```\n[[a]] #x\n```\n[[b]] #t"),
        (vec!["b".to_string()], vec!["t".to_string()])
    );
    assert_eq!(collect("```\n[[a]] never closed").0, vec!["a".to_string()]);
    assert_eq!(
        collect("~~~\n[[a]]\n```\n[[b]]\n~~~\n[[c]]").0,
        vec!["c".to_string()]
    );
}

/// Fences in lists and quotes are code too, and a longer fence can hold a
/// shorter one. Read as text, their content was indexed, renamed, and shown
/// as literal HTML.
#[test]
fn fences_in_lists_quotes_and_longer_fences_are_code() {
    for doc in [
        "- step\n\n  ```bash\n  [[ -f x ]]; echo #hi\n  ```\n[[b]] #t",
        "1. ```\n   [[a]] #x\n   ```\n[[b]] #t",
        "- ```\n  [[a]] #x\n- [[b]] #t",
        "\t```\n\t[[a]] #x\n\t```\n[[b]] #t",
        "> [!note]\n> ```\n> [[a]] #x\n> ```\n> [[b]] #t",
        "> - ```\n>   [[a]] #x\n>   ```\n> [[b]] #t",
        "> ```\n> [[a]] #x\n\n[[b]] #t",
        "````md\n```\n[[a]]\n```\n#x\n````\n[[b]] #t",
        "```md\n- x\n    ```\n    [[a]] #x\n    ```\n```\n[[b]] #t",
        "```\n```js\n[[a]] #x\n```\n[[b]] #t",
    ] {
        assert_eq!(
            collect(doc),
            (vec!["b".to_string()], vec!["t".to_string()]),
            "{doc:?}"
        );
    }
    // Not fences: inline code, a missing closer, a closer only in a quote.
    assert_eq!(collect("  ```x``` [[b]]").0, ["b"]);
    assert_eq!(collect("  ```\n  [[b]]").0, ["b"]);
    assert_eq!(collect("```\n[[b]]\n> ```\n").0, ["b"]);
}

#[test]
fn backtick_runs_close_on_a_run_of_the_same_length() {
    assert_eq!(collect("use ``[[a]] #x`` ok [[b]] #t").0, ["b"]);
    assert_eq!(collect("`` a`[[a]] `` [[b]]").0, ["b"]);
    // A stray backtick (a feet mark, a typo) is text, not an opener.
    assert_eq!(
        collect("5` then [[a]] #x\n`[[c]]`"),
        (vec!["a".to_string()], vec!["x".to_string()])
    );
    assert_eq!(collect("`` [[a]] ` [[b]]").0, ["a", "b"]);
    assert_eq!(
        code_ranges("a `b` ``c` d``\n```\n`x`\n```\ne`"),
        [2..5, 6..14, 15..27]
    );
}

#[test]
fn unmatched_backtick_runs_scan_in_linear_time() {
    // One line, every run a different length than its neighbours.
    let doc = "`a``b```c````d".repeat(10_000) + "`````";
    let distinct: String = (1..2_000).map(|n| "`".repeat(n) + "x").collect();
    for doc in [&doc, &distinct] {
        let started = std::time::Instant::now();
        let _ = collect(doc);
        let elapsed = started.elapsed();
        assert!(elapsed.as_millis() < 500, "took {elapsed:?}");
    }
}

#[test]
fn link_targets_entities_and_attributes_are_not_tags() {
    assert!(
        collect("- [Setup](#setup) [B](<#b c>) &#x27; <a href=\"#top\"> <i id='#z'>")
            .1
            .is_empty()
    );
    assert_eq!(collect("(#a) \"#b\" [#c] a:#d").1, ["a", "b", "c", "d"]);
}

#[test]
fn a_tag_can_follow_any_character_that_is_not_part_of_a_word() {
    assert_eq!(
        collect("\u{3000}#タグ \u{a0}#nb 。#文 \u{2192}#arrow").1,
        ["タグ", "nb", "文", "arrow"]
    );
    assert!(collect("\u{e9}#x 日本#x e\u{301}#x \u{928}\u{94d}#x")
        .1
        .is_empty());
}

#[test]
fn combining_marks_and_joiners_stay_in_a_tag_name() {
    for tag in [
        "हिन्दी",
        "ที่นี่",
        "cafe\u{301}/x",
        "בְּרֵאשִׁית",
        "مَرْحَبًا",
        "می\u{200c}خواهم",
        "ক্\u{200d}ষ",
    ] {
        assert_eq!(collect(&format!("#{tag} y")).1, [tag]);
    }
    // Neither a mark nor a joiner starts a name; a joiner does not end one.
    assert!(collect("#\u{301}a").1.is_empty());
    assert_eq!(collect("#a\u{200d} b").1, ["a"]);
}

#[test]
fn mark_ranges_are_sorted_and_do_not_overlap() {
    assert!(MARKS.iter().all(|&(a, b)| a <= b));
    assert!(MARKS.windows(2).all(|w| w[0].1 < w[1].0));
}

#[test]
fn an_escaped_pipe_belongs_to_the_separator() {
    assert_eq!(split_alias("Note\\|a"), ("Note", Some("a")));
    assert_eq!(split_alias("Note|a\\|b"), ("Note", Some("a\\|b")));
    assert_eq!(split_alias("Note\\"), ("Note\\", None));
}

/// Guards the O(N) property: asking whether an opener has a closer must
/// not search the rest of the text once per opener.
#[test]
fn fence_heavy_documents_scan_in_linear_time() {
    let docs = [
        "```a\n".repeat(40_000),
        "```\n~~~\n".repeat(40_000),
        "a`\n```\n".repeat(40_000),
        format!("{}~~~\n", "```\nx\n".repeat(40_000)),
        "- ```a\n".repeat(10_000),
        "> ```a\n".repeat(10_000),
        format!("{}{}", "````a\n".repeat(10_000), "```\n".repeat(10_000)),
    ];
    for doc in &docs {
        let started = std::time::Instant::now();
        let _ = collect(doc);
        let elapsed = started.elapsed();
        assert!(elapsed.as_millis() < 500, "took {elapsed:?}");
    }
}

#[test]
fn finds_links_after_unclosed_openers() {
    assert_eq!(collect("[[a]] [[ [[b]] ![[c]]").0, vec!["a", " [[b", "c"]);
    assert_eq!(collect("[[ ]] [[x").0, vec![" "]);
    assert!(collect("[[[[[[").0.is_empty());
}

/// Each unclosed `[[` used to search to the end of the text again.
/// Compare a small and a 4x input: linear time stays near 4x, quadratic
/// time is near 16x. Best of five runs to keep timer noise out.
#[test]
fn unclosed_openers_scan_in_linear_time() {
    fn best(n: usize) -> std::time::Duration {
        let text = "[[".repeat(n);
        (0..5)
            .map(|_| {
                let t = std::time::Instant::now();
                assert!(collect(&text).0.is_empty());
                t.elapsed()
            })
            .min()
            .unwrap()
    }
    let small = best(16_000).as_nanos().max(1);
    let large = best(64_000).as_nanos();
    assert!(large / small < 10, "small {small} ns, large {large} ns");
}
