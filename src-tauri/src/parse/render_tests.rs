//! Sanitizer regression tests for the `data-*` allowlist in
//! [`super::render`], driven through the public `render` so ammonia's
//! attribute filter is exercised on real output.

use crate::parse::render;

#[test]
fn raw_data_attributes_in_note_html_are_stripped() {
    // `data-action` is the live gadget: a click on the rendered element would
    // be dispatched as an app command by the frontend's delegated handler.
    let html = render(
        "<div data-action=\"create-base\">x</div>\n\n<span data-action=\"open-settings\" data-foo=\"bar\">y</span>",
        |_| None,
    );
    assert!(
        !html.contains("data-"),
        "a raw data-* attribute survived sanitization: {html}"
    );
    // The elements and their text stay; only the attributes go.
    assert!(
        html.contains(">x<") && html.contains(">y<"),
        "elements were dropped, not just the attributes: {html}"
    );
}

#[test]
fn allowed_data_attributes_are_tag_scoped() {
    // Each of the four admitted names belongs to ONE tag. Written by hand on
    // any other element it is stripped like every other `data-*`.
    let html = render(
        "<div data-wikilink=\"a\" data-embed=\"b\">1</div>\n\n<a href=\"#\" data-embed=\"d\" data-callout=\"e\">2</a>\n\n<span data-callout=\"f\" data-wikilink=\"g\">3</span>",
        |_| None,
    );
    assert!(
        !html.contains("data-"),
        "a misplaced data-* attribute survived sanitization: {html}"
    );
}

#[test]
fn renderer_emitted_data_attributes_survive() {
    // Unresolved link + embed: the frontend's hover preview and its
    // "create this file" affordance key off these attributes.
    let html = render("[[Missing]] and ![[Gone.png]]", |_| None);
    assert!(html.contains("data-wikilink=\"Missing\""), "{html}");
    assert!(html.contains("data-embed=\"Gone.png\""), "{html}");

    // Callouts: the type drives styling, the fold marker the collapse toggle.
    let callout = render("> [!note] Title\n> Body", |_| None);
    assert!(callout.contains("data-callout=\"note\""), "{callout}");
    let folded = render("> [!note]- Title\n> Body", |_| None);
    assert!(folded.contains("data-callout-fold=\"-\""), "{folded}");

    // Task status: a CSS hook on the item and its checkbox.
    let task = render("- [-] cancelled", |_| None);
    assert!(
        task.contains("<li class=\"task-list-item is-checked\" data-task=\"-\">"),
        "{task}"
    );
    assert!(task.contains("data-task=\"-\" checked"), "{task}");
}

#[test]
fn data_task_is_scoped_to_li_and_input() {
    // Written by hand on any other element it is stripped like any data-*.
    let html = render(
        "<div data-task=\"x\">a</div>\n\n<span data-task=\"x\">b</span>\n\n<a href=\"#\" data-task=\"x\">c</a>",
        |_| None,
    );
    assert!(!html.contains("data-task"), "{html}");
}

#[test]
fn resolved_link_keeps_its_subpath() {
    let html = super::render("[[Note#My Heading]] [[Note#^b1|x]]", |_| {
        Some("N/Note.md".into())
    });
    assert!(html.contains("href=\"N/Note.md#My Heading\""), "{html}");
    assert!(html.contains("href=\"N/Note.md#^b1\""), "{html}");
}

#[test]
fn media_embeds_render_as_audio_and_video_elements() {
    // An `<img>` for a video showed one still frame, and a click opened the
    // image viewer. Audio/video embeds get their own element with controls.
    let resolve = |t: &str| Some(t.to_string());
    let html = render("![[clips/My Clip.MP4]]\n\n![[song.mp3]]", resolve);
    assert!(
        html.contains("<video src=\"clips/My Clip.MP4\" controls"),
        "video embed not rendered as <video>: {html}"
    );
    assert!(
        html.contains("<audio src=\"song.mp3\" controls"),
        "audio embed not rendered as <audio>: {html}"
    );
    assert!(
        !html.contains("<img"),
        "media embed still emitted <img>: {html}"
    );
}

#[test]
fn pdf_and_image_embeds_stay_img() {
    // The PDF post-processor selects `img[src$=".pdf"]`; images are unchanged.
    let html = render("![[doc.pdf]]\n\n![[pic.png]]", |t| Some(t.to_string()));
    assert!(
        html.contains("<img src=\"doc.pdf\""),
        "pdf embed changed: {html}"
    );
    assert!(
        html.contains("<img src=\"pic.png\""),
        "image embed changed: {html}"
    );
}

#[test]
fn comment_markers_inside_and_outside_code_strip_correctly() {
    let s = "a %%hidden%% b `x %% y` c\n```\n%%\n```\n%%gone%% d";
    assert_eq!(
        super::strip_comments(s),
        "a  b `x %% y` c\n```\n%%\n```\n d"
    );
}

/// Every `%%` marker used to be checked against every code span:
/// O(markers x spans). A note of "`a`%%" repeated is all of both.
#[test]
fn strip_comments_is_linear_in_markers_and_code_spans() {
    let s = "`a`%%".repeat(60_000);
    let started = std::time::Instant::now();
    let _ = super::strip_comments(&s);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "took {:?}",
        started.elapsed()
    );
}

/// A note opening with YAML frontmatter. The `[[link]]` and `#tag` inside the
/// YAML must never reach the HTML (as text or as wikilink markup).
const FRONTMATTER_NOTE: &str = "---\nstatus: active\nowner: \"[[Me]]\"\ntags: [project, garden]\nnote: #inyaml\n---\n# Title\n\nBody with [[Other]].\n";

fn assert_frontmatter_hidden(html: &str) {
    // `---` became `<hr>` and the YAML lines plus the closing `---` a setext
    // `<h2>` when the frontmatter was handed to pulldown-cmark.
    assert!(
        !html.contains("<hr"),
        "frontmatter rendered as <hr>: {html}"
    );
    assert!(
        !html.contains("<h2"),
        "frontmatter rendered as heading: {html}"
    );
    for yaml in ["status", "active", "owner", "Me", "garden", "inyaml"] {
        assert!(!html.contains(yaml), "YAML text `{yaml}` leaked: {html}");
    }
    assert!(html.contains("Title</h1>"), "body heading lost: {html}");
    assert!(
        html.contains("data-wikilink=\"Other\""),
        "body link lost: {html}"
    );
}

#[test]
fn frontmatter_is_not_rendered() {
    assert_frontmatter_hidden(&render(FRONTMATTER_NOTE, |_| None));
}

#[test]
fn frontmatter_is_not_rendered_for_publish() {
    let page = super::render_for_publish(FRONTMATTER_NOTE, true, |_| None, |_| None, |_| None);
    assert_frontmatter_hidden(&page.html);
    assert!(
        !page.plain_excerpt.contains("status"),
        "{}",
        page.plain_excerpt
    );
}

#[test]
fn thematic_break_without_frontmatter_still_renders() {
    // Only a leading, closed `---` block is frontmatter.
    let html = render("Intro\n\n---\n\nAfter\n", |_| None);
    assert!(html.contains("<hr"), "{html}");
    let unclosed = render("---\nnot: closed\n", |_| None);
    assert!(unclosed.contains("<hr"), "{unclosed}");
}

#[test]
fn crlf_frontmatter_is_not_rendered() {
    // A note saved with Windows line endings: the properties panel
    // (`extract_frontmatter`) already reads this block as frontmatter.
    let crlf = FRONTMATTER_NOTE.replace('\n', "\r\n");
    assert_frontmatter_hidden(&render(&crlf, |_| None));
}

#[test]
fn task_list_items_keep_a_disabled_checkbox() {
    let html = render("- [ ] open\n- [x] done\n", |_| None);
    assert_eq!(
        html.matches("<input").count(),
        2,
        "both checkboxes survive: {html}"
    );
    assert!(html.contains("type=\"checkbox\""), "{html}");
    assert!(html.contains("disabled=\"\""), "{html}");
    assert!(html.contains("class=\"task-list-item-checkbox\""), "{html}");
    assert_eq!(html.matches("checked=\"\"").count(), 1, "{html}");
}

// An item that is only a marker (`- [ ]` then end of line) is an empty task,
// as in Obsidian and cmark-gfm. pulldown-cmark 0.12 left it as the text
// "[ ]"; 0.13 fixed that (pulldown-cmark #1017).
#[test]
fn a_marker_only_task_item_is_an_empty_checkbox() {
    let html = render("- [ ]\n- [x]\n", |_| None);
    assert_eq!(html.matches("<input").count(), 2, "{html}");
    assert_eq!(html.matches("checked=\"\"").count(), 1, "{html}");
    assert!(!html.contains("[ ]"), "{html}");
}

#[test]
fn raw_html_inputs_are_forced_to_disabled_checkboxes() {
    let html = render(
        "<input type=\"file\" name=\"f\" formaction=\"https://x\" onclick=\"a()\">\n\n\
         <input type=\"image\" src=\"https://x/p.png\">\n\n<input value=\"typed\" autofocus>",
        |_| None,
    );
    assert_eq!(html.matches("<input").count(), 3, "{html}");
    assert_eq!(html.matches("type=\"checkbox\"").count(), 3, "{html}");
    assert_eq!(html.matches("disabled=\"\"").count(), 3, "{html}");
    for gone in [
        "file",
        "image",
        "formaction",
        "onclick",
        "src=",
        "value=",
        "autofocus",
        "name=",
    ] {
        assert!(!html.contains(gone), "{gone} survived: {html}");
    }
}

#[test]
fn table_alignment_survives_as_text_align_only() {
    let html = render(
        "| a | b | c | d |\n| :-- | :-: | --: | --- |\n| 1 | 2 | 3 | 4 |\n",
        |_| None,
    );
    for align in ["left", "center", "right"] {
        assert!(
            html.contains(&format!("<th style=\"text-align: {align}\">")),
            "{align} header: {html}"
        );
        assert!(
            html.contains(&format!("<td style=\"text-align: {align}\">")),
            "{align} cell: {html}"
        );
    }
    assert!(html.contains("<th>d</th>"), "{html}");
}

#[test]
fn raw_html_cell_and_other_styles_are_stripped() {
    let html = render(
        "<table><tr><td style=\"background:url(https://x/t.png)\">a</td>\
         <td style=\"text-align: right; position: fixed\">b</td></tr></table>\n\n\
         <p style=\"text-align: right\">c</p>",
        |_| None,
    );
    assert!(!html.contains("style="), "{html}");
}

#[test]
fn wikilink_without_alias_shows_its_subpath_as_a_breadcrumb() {
    // Obsidian (app.js 1.15.1) shows a link with no alias as
    // `target.split("#").filter(nonEmpty).join(" > ")`.
    let resolve = |t: &str| {
        let name = t.split('#').next().unwrap_or("");
        (name == "Note" || name.is_empty()).then(|| "Note.md".to_string())
    };
    let html = render(
        "[[Note#Section A]] [[Note#A#B]] [[Note#^blk]] [[#Local]] [[Note#A|Alias]] [[Missing#X]]",
        resolve,
    );
    for text in [
        ">Note &gt; Section A</a>",
        ">Note &gt; A &gt; B</a>",
        ">Note &gt; ^blk</a>",
        ">Local</a>",
        ">Alias</a>",
        ">Missing &gt; X</a>",
    ] {
        assert!(html.contains(text), "missing `{text}`: {html}");
    }
    // Only the text changes: the link still targets the subpath.
    assert!(html.contains("href=\"Note.md#Section A\""), "{html}");
    assert!(html.contains("data-wikilink=\"Missing#X\""), "{html}");
}

#[test]
fn note_embed_without_alias_uses_the_breadcrumb_as_alt() {
    let html = render("![[Note#Section A]]", |_| Some("Note.md".to_string()));
    assert!(html.contains("alt=\"Note &gt; Section A\""), "{html}");
    assert!(html.contains("src=\"Note.md#Section A\""), "{html}");
}

#[test]
fn text_after_an_embed_line_is_still_markdown() {
    // A line that is one complete tag starts an HTML block, and everything up
    // to the next blank line came out as raw Markdown.
    let resolve = |t: &str| Some(t.to_string());
    for (md, want) in [
        (
            "![[pic.png]]\n**bold** *it*",
            "<strong>bold</strong> <em>it</em>",
        ),
        (
            "![[pic.png]]\n![[b.png]]\n**bold**",
            "<strong>bold</strong>",
        ),
        ("![[pic.png]]\n# Head", "Head</h1>"),
        ("![[pic.png]]\n- a", "<li>a</li>"),
        ("- ![[pic.png]]\n  **bold**", "<strong>bold</strong>"),
        ("![[Note.md#Part]]\n**bold**", "<strong>bold</strong>"),
        ("![[pic.png|200]]\n**bold**", "<strong>bold</strong>"),
    ] {
        let page = super::render_for_publish(md, true, resolve, resolve, |_| None);
        for html in [render(md, resolve), page.html] {
            assert!(html.contains(want), "{md:?}: {html}");
            assert!(
                html.contains("<img src=") && !html.contains("</img>"),
                "{html}"
            );
        }
    }
}

#[test]
fn an_escaped_pipe_in_a_table_link_is_the_separator() {
    let html = render(
        "| a | b |\n| - | - |\n| [[Note\\|Al]] | ![[pic.png\\|100]] ![[pic.png\\|cap\\|50]] |\n",
        |t| match t {
            "Note" => Some("x/Note.md".into()),
            "pic.png" => Some("pic.png".into()),
            _ => None,
        },
    );
    assert!(html.contains("<td><a href=\"x/Note.md\""), "{html}");
    assert!(html.contains(">Al</a></td>"), "{html}");
    assert!(html.contains("width=\"100\""), "{html}");
    assert!(html.contains("alt=\"cap\" width=\"50\""), "{html}");
}

#[test]
fn links_inside_code_are_shown_as_written() {
    for md in [
        "- step\n\n  ```bash\n  if [[ -f x ]]; then echo #hi; fi\n  ```",
        "> [!note]\n> ```\n> [[ -f x ]] #hi\n> ```",
        "````\n```\n[[ -f x ]] #hi\n```\n````",
        "use `` [[ -f x ]] #hi `` ok",
    ] {
        let html = render(md, |_| None);
        assert!(html.contains("[[ -f x ]]"), "{md:?}: {html}");
        assert!(!html.contains("wikilink"), "{md:?}: {html}");
    }
    let stray = render("5` then [[Note]]", |_| Some("Note.md".into()));
    assert!(stray.contains("href=\"Note.md\""), "{stray}");
    // The comment stripper follows the same rules.
    assert_eq!(
        super::strip_comments("- ```\n  %%x%%\n  ```\n%%gone%%a"),
        "- ```\n  %%x%%\n  ```\na"
    );
    // Never closed: shown as code to the end, so it is kept whole.
    let open = "%%gone%%\n```mermaid\n%%{init: {}}%%\ngraph TD";
    assert_eq!(super::strip_comments(open), open.replace("%%gone%%", ""));
}

#[test]
fn a_same_note_heading_link_is_not_shown_as_missing() {
    let html = render("[[#Local]]", |_| None);
    assert!(html.contains("data-wikilink=\"#Local\""), "{html}");
    assert!(!html.contains("wikilink-unresolved"), "{html}");
    for md in ["[[Missing#X]]", "[[#]]"] {
        assert!(render(md, |_| None).contains("wikilink-unresolved"), "{md}");
    }
    let page = super::render_for_publish("[[#Local]]", true, |_| None, |_| None, |_| None);
    assert!(page.html.contains("wikilink-unresolved"), "{}", page.html);
}

#[test]
fn publish_uses_finished_hrefs_and_links_embedded_pages() {
    let md = "[[N#A b]] ![[N]] ![[doc.pdf]] ![[p.png]] [m](x.md) %% #hid [[Secret]] %% #seen";
    let page = super::render_for_publish(
        md,
        true,
        |_| Some("C%23/N.html#user-content-h-a-b".into()),
        |t| {
            Some(match t {
                "N" => "C%23/N.html".into(),
                other => other.into(),
            })
        },
        |dest| Some(format!("up/{dest}#h")),
    );
    for part in [
        "href=\"C%23/N.html#user-content-h-a-b\"",
        "<a class=\"wikilink\" href=\"C%23/N.html\"",
        "<a class=\"wikilink\" href=\"doc.pdf\"",
        "<img src=\"p.png\"",
        "href=\"up/x.md#h\"",
    ] {
        assert!(page.html.contains(part), "{part} missing in {}", page.html);
    }
    assert_eq!(page.wikilinks, ["N#A b", "N", "doc.pdf", "p.png"]);
    assert_eq!(page.tags, ["seen"], "comments are not on the page");
}

#[test]
fn app_links_keep_their_subpath_below_a_folder_with_a_hash() {
    let html = super::render("[[Note#Top]]", |_| Some("C#/Note.md".into()));
    assert!(html.contains("href=\"C#/Note.md#Top\""), "{html}");
}
