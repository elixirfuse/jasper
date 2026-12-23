//! Hostile-input and edge-case tests for the HTML converter: inputs an
//! attacker-written export can carry (huge counts, deep nesting, wide
//! tables) must neither panic, overflow the stack, nor blow up output.

use super::*;

/// Run `f` on a thread with the 2 MiB stack worker threads get by default,
/// so a recursion regression aborts here instead of only on small stacks.
fn on_small_stack<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(f)
        .expect("spawn")
        .join()
        .expect("converter thread panicked")
}

#[test]
fn ordered_list_start_at_u64_max_does_not_overflow() {
    // `counter += 1` past u64::MAX panicked in debug builds.
    let md = html_to_markdown("<ol start=\"18446744073709551615\"><li>a</li><li>b</li></ol>");
    assert!(md.starts_with("18446744073709551615. a"), "{md}");
    assert!(md.contains("b"));
}

#[test]
fn long_backtick_run_in_inline_code_is_linear() {
    // The delimiter loop re-counted its own chars per push: O(n^2).
    let run = "`".repeat(200_000);
    let started = std::time::Instant::now();
    let md = html_to_markdown(&format!("<p><code>{run}</code></p>"));
    let fence = "`".repeat(200_001);
    assert!(md.starts_with(&format!("{fence} {run} {fence}")));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn wide_table_with_many_short_rows_does_not_amplify() {
    // One W-cell row plus N one-cell rows used to pad every row to W:
    // output N*W*3 bytes from N+W cells of input.
    let wide: String = "<td>x</td>".repeat(4_000);
    let short: String = "<tr><td>y</td></tr>".repeat(4_000);
    let html = format!("<table><tr>{wide}</tr>{short}</table>");
    let md = html_to_markdown(&html);
    assert!(
        md.len() < html.len() * 16,
        "{} bytes of markdown from {} bytes of html",
        md.len(),
        html.len()
    );
    // Every cell's content survives.
    assert_eq!(md.matches('x').count(), 4_000);
    assert_eq!(md.matches('y').count(), 4_000);
}

#[test]
fn ragged_small_tables_are_still_padded() {
    let md = html_to_markdown(
        "<table><tr><th>A</th><th>B</th><th>C</th></tr><tr><td>1</td></tr></table>",
    );
    assert_eq!(md, "| A | B | C |\n| --- | --- | --- |\n| 1 |  |  |");
}

#[test]
fn deeply_nested_markup_survives_a_small_stack() {
    for (open, close) in [
        ("<div>", "</div>"),
        ("<blockquote>", "</blockquote>"),
        ("<ul><li>", "</li></ul>"),
        ("<b>", "</b>"),
        ("<span>", "</span>"),
        ("<a href=\"x\">", "</a>"),
        ("<table><tr><td>", "</td></tr></table>"),
    ] {
        let depth = 5_000;
        let html = format!("{}deep{}", open.repeat(depth), close.repeat(depth));
        let md = on_small_stack(move || html_to_markdown(&html));
        assert!(!md.is_empty(), "nesting {open} lost everything");
    }
}

#[test]
fn unterminated_constructs_do_not_panic() {
    for html in [
        "<",
        "<a",
        "<a href=\"",
        "<!--",
        "<!doctype",
        "<?xml",
        "<div/",
        "</",
        "<\u{e9}>",
        "x<\u{1F642}",
        "<p>\u{FFFD}<b>\u{0}</b>",
    ] {
        let _ = html_to_markdown(html);
    }
}

#[test]
fn heading_inside_deep_inline_does_not_reset_unbounded() {
    // Inline content never re-enters block mode, so a heading's depth reset
    // cannot be chained into unbounded recursion.
    let html = format!("<h1>{}x{}</h1>", "<i>".repeat(3_000), "</i>".repeat(3_000));
    let md = on_small_stack(move || html_to_markdown(&html));
    assert!(md.contains('x'));
}

#[test]
fn clip_depth_nesting_keeps_full_structure() {
    // Saved pages and web clips nest 40-70 wrappers deep; at the old
    // 64-level limit their lists flattened into run-on text.
    let html = format!(
        "{}<ul><li>one</li><li>two</li></ul>{}",
        "<div>".repeat(100),
        "</div>".repeat(100)
    );
    let md = on_small_stack(move || html_to_markdown(&html));
    assert_eq!(md, "- one\n- two");
}

#[test]
fn past_the_depth_limit_images_and_link_targets_survive() {
    // The over-deep fallback used to keep only text, silently dropping
    // every embed and href below the cutoff.
    let html = format!(
        "{}<p>see <a href=\"https://x.test/p\">page</a> <img src=\"a.png\" alt=\"A\"></p>{}",
        "<div>".repeat(2_000),
        "</div>".repeat(2_000)
    );
    let md = on_small_stack(move || html_to_markdown(&html));
    assert!(md.contains("[page](https://x.test/p)"), "{md}");
    assert!(md.contains("![A](a.png)"), "{md}");
}

#[test]
fn a_hundred_thousand_deep_nest_survives_a_small_stack() {
    // The raised limit must still stop recursion well inside a 2 MiB
    // worker stack. Only tags html5ever nests in linear time are run this
    // deep: block tags cost it O(n^2) scope checks (about 8 s for 20k
    // `<div>` in a debug build), which is the parser, not this converter.
    for (open, close) in [
        ("<span>", "</span>"),
        ("<font>", "</font>"),
        ("<a href=\"x\">", "</a>"),
    ] {
        let depth = 100_000;
        let html = format!("{}deep{}", open.repeat(depth), close.repeat(depth));
        let md = on_small_stack(move || html_to_markdown(&html));
        assert!(md.contains("deep"), "nesting {open} lost its text");
    }
}

#[test]
fn every_nesting_shape_at_the_depth_limit_fits_a_small_stack() {
    // Just past MAX_DEPTH is where the converter's recursion is deepest;
    // each shape walks a different chain of frames per level.
    let depth = MAX_DEPTH + 50;
    for (open, close) in [
        ("<div>", "</div>"),
        ("<blockquote>", "</blockquote>"),
        ("<ul><li>", "</li></ul>"),
        ("<ol><li><p>", "</p></li></ol>"),
        ("<table><tr><td>", "</td></tr></table>"),
        ("<b>", "</b>"),
        ("<i><span>", "</span></i>"),
        ("<div><span>", "</span></div>"),
        ("<h1><a href=\"x\">", "</a></h1>"),
        ("<pre><code>", "</code></pre>"),
        ("<x-a><div>", "</div></x-a>"),
        ("<ul><li><font><div>", "</div></font></li></ul>"),
        ("<a href=\"x\"><div>", "</div></a>"),
        ("<mark><p>", "</p></mark>"),
    ] {
        let html = format!("{}deep{}", open.repeat(depth), close.repeat(depth));
        let md = on_small_stack(move || html_to_markdown(&html));
        assert!(md.contains("deep"), "nesting {open} lost its text");
    }
}

#[test]
fn an_evernote_code_block_continues_the_render_depth() {
    // The style-driven code block reads its text with its own walker. It
    // must continue the renderer's depth, not restart at 0: restarting
    // stacked the two caps (MAX_DEPTH render frames plus MAX_DEPTH * 2
    // more), so text this deep was still read.
    let outer = MAX_DEPTH - 2;
    let inner = MAX_DEPTH + 150;
    let html = format!(
        "{}<div style=\"-en-codeblock:true\">{}deepcode{}</div>{}",
        "<blockquote>".repeat(outer),
        "<div>".repeat(inner),
        "</div>".repeat(inner),
        "</blockquote>".repeat(outer),
    );
    let md = on_small_stack(move || html_to_markdown(&html));
    assert!(!md.contains("deepcode"), "read past the combined depth cap");
}

#[test]
fn heading_continues_the_render_depth() {
    // render_heading used to reset depth to 1, so wrapping a heading near
    // MAX_DEPTH and nesting inline tags inside it stacked two depth budgets.
    let outer = MAX_DEPTH - 2;
    let inner = MAX_DEPTH + 50;
    let html = format!(
        "{}<h1>{}deepheading{}</h1>{}",
        "<div>".repeat(outer),
        "<span>".repeat(inner),
        "</span>".repeat(inner),
        "</div>".repeat(outer),
    );
    let md = on_small_stack(move || html_to_markdown(&html));
    assert!(md.contains("deepheading"));
}

#[test]
fn blocks_below_many_inline_wrappers_stay_separate() {
    let html = format!(
        "{}{}{}",
        "<x-a>".repeat(200),
        "<p>word</p>".repeat(20_000),
        "</x-a>".repeat(200)
    );
    let md = on_small_stack(move || html_to_markdown(&html));
    assert_eq!(md.split("\n\n").filter(|p| *p == "word").count(), 20_000);
}

#[test]
fn nested_emphasis_around_many_paragraphs_does_not_amplify() {
    // Each paragraph gets its own markers; one pair per nesting level
    // would multiply the output by the nesting depth.
    let html = format!(
        "{}{}{}",
        "<b><i>".repeat(100),
        "x<br><br>".repeat(5_000),
        "</i></b>".repeat(100)
    );
    let md = html_to_markdown(&html);
    assert_eq!(md.matches('x').count(), 5_000);
    assert!(md.len() < html.len() * 4, "{} bytes", md.len());
}
