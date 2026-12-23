//! Rendered-output tests for the task and tag passes in `tasks_tags.rs`,
//! driven through the public `render` so ammonia's allowlist is exercised.

use crate::parse::{render, render_for_publish};

fn r(md: &str) -> String {
    render(md, |_| None)
}

// ── Tasks ───────────────────────────────────────────────────────────────

#[test]
fn custom_status_task_renders_as_a_checked_task_item() {
    // Obsidian: any single character in the brackets is a task, checked
    // unless it is a space. `[-]` (cancelled) is the common one.
    let html = r("- [-] Cancelled task\n");
    assert!(
        html.contains("<li class=\"task-list-item is-checked\" data-task=\"-\">"),
        "{html}"
    );
    assert!(html.contains("checked=\"\""), "{html}");
    assert!(html.contains("class=\"task-list-item-checkbox\""), "{html}");
    assert!(html.contains("disabled=\"\""), "{html}");
    assert!(
        !html.contains("[-]"),
        "marker text must be consumed: {html}"
    );
    assert!(html.contains("Cancelled task"), "{html}");
}

#[test]
fn standard_tasks_carry_data_task_and_state_class() {
    let html = r("- [ ] open\n- [x] done\n- [X] upper\n");
    assert!(
        html.contains("<li class=\"task-list-item\" data-task=\"\">"),
        "{html}"
    );
    assert!(
        html.contains("<li class=\"task-list-item is-checked\" data-task=\"x\">"),
        "{html}"
    );
    // pulldown-cmark does not report which of `x`/`X` it saw.
    assert_eq!(html.matches("data-task=\"x\"").count(), 4, "{html}");
    assert_eq!(html.matches("<input").count(), 3, "{html}");
    assert_eq!(html.matches("checked=\"\"").count(), 2, "{html}");
}

#[test]
fn loose_list_custom_task_and_html_special_marker_are_safe() {
    // Loose list: the marker sits behind a <p>.
    let html = r("- [-] one\n\n- [/] two\n");
    assert!(html.contains("data-task=\"-\""), "{html}");
    assert!(html.contains("data-task=\"/\""), "{html}");
    assert!(!html.contains("[-]") && !html.contains("[/]"), "{html}");
    // A quote or angle bracket in the marker must not break the attribute.
    let html = r("- [\"] quote\n- [<] lt\n");
    assert!(!html.contains("data-task=\"\"\""), "{html}");
    assert_eq!(html.matches("<input").count(), 2, "{html}");
}

#[test]
fn bracket_text_that_is_not_a_marker_stays_text() {
    // Two characters, no space after, or not at the start: plain items.
    let html = r("- [ab] two chars\n- [-]nospace\n- text [-] later\n");
    assert!(!html.contains("<input"), "{html}");
    assert!(!html.contains("data-task"), "{html}");
    assert!(html.contains("[ab] two chars"), "{html}");
}

// ── Tags ────────────────────────────────────────────────────────────────

#[test]
fn inline_tags_render_as_tag_links() {
    let html = r("Escaped and a #tag plus #nested/tag.");
    assert!(html.contains("<a href=\"#tag\" class=\"tag\""), "{html}");
    assert!(html.contains(">#tag</a>"), "{html}");
    assert!(
        html.contains("<a href=\"#nested/tag\" class=\"tag\""),
        "{html}"
    );
    assert!(html.contains(">#nested/tag</a>."), "{html}");
}

#[test]
fn non_tags_stay_plain_text() {
    // Digits only, mid-word, inline code, fenced code, link text.
    let html = r("#123 a#b `#code`\n\n```\n#fenced\n```\n\n[#inlink](https://x.y)\n");
    assert!(!html.contains("class=\"tag\""), "{html}");
}

#[test]
fn tags_in_headings_and_callout_titles_render() {
    let html = r("## Topic #heading\n\n> [!note] Title #intitle\n> body #inbody\n");
    for t in ["heading", "intitle", "inbody"] {
        assert!(
            html.contains(&format!("<a href=\"#{t}\" class=\"tag\"")),
            "{t}: {html}"
        );
    }
}

#[test]
fn publish_renders_tags_and_keeps_their_text_in_the_excerpt() {
    let page = render_for_publish(
        "## Topic #tag\n\nBody #x here.",
        true,
        |_| None,
        |_| None,
        |_| None,
    );
    assert!(page.html.contains("class=\"tag\""), "{}", page.html);
    assert!(page.plain_excerpt.contains("#x"), "{}", page.plain_excerpt);
}
