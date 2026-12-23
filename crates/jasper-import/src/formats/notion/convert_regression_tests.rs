//! Regressions in the page body and property conversion.

use super::*;

const ID: &str = "0123456789abcdef0123456789abcdef";

fn convert_page(rows: &str, body: &str) -> String {
    let html = format!(
        "<html><head><title>Page</title></head><body><article id=\"{ID}\"><table class=\"properties\"><tbody>{rows}</tbody></table><div class=\"page-body\">{body}</div></article></body></html>"
    );
    let info = NotionResolverInfo::new(String::new(), false);
    convert_html_to_markdown(&info, "", &html, None, &mut |_, _| {}).unwrap()
}

fn row(kind: &str, value: &str) -> String {
    format!("<tr class=\"property-row property-row-{kind}\"><th>P</th><td>{value}</td></tr>")
}

fn callout(content: &str) -> String {
    format!("<figure class=\"callout\"><div>icon</div><div>{content}</div></figure>")
}

fn equation(tex: &str) -> String {
    format!(
        "<figure class=\"equation\"><div><math><annotation encoding=\"application/x-tex\">{tex}</annotation></math></div></figure>"
    )
}

#[test]
fn nested_callouts_keep_their_text() {
    let inner = callout("<p>Inner title</p><p>Inner text</p>");
    let middle = callout(&format!("<p>Middle title</p>{inner}<p>Middle text</p>"));
    let body = callout(&format!("<p>Outer title</p>{middle}<p>Outer text</p>"));
    assert_eq!(
        convert_page("", &body),
        "> [!important] Outer title\n>\n> > [!important] Middle title\n> >\n> > > [!important] Inner title\n> > >\n> > > Inner text\n> >\n> > Middle text\n>\n> Outer text"
    );
}

#[test]
fn code_and_equations_are_not_escaped_as_prose() {
    let code = r"#include &lt;x&gt;
a\\[0\\] = b\\c #tag";
    let body = format!(
        "<pre class=\"code\"><code>{code}</code></pre><ul><li><p>in a list</p><pre class=\"code\"><code>#two\\\\[1\\\\]</code></pre></li></ul><p>inline <code>#three \\\\[2\\\\]</code> and #four</p>{}",
        equation(r"x \\[2pt] \#5 \\ y")
    );
    let markdown = convert_page("", &body);
    for kept in [
        "#include <x>\na\\\\[0\\\\] = b\\\\c #tag",
        "  #two\\\\[1\\\\]",
        "`#three \\\\[2\\\\]`",
        "$$x \\\\[2pt] \\#5 \\\\ y$$",
        // Prose still loses its accidental tags.
        "and \\#four",
    ] {
        assert!(markdown.contains(kept), "missing {kept:?} in:\n{markdown}");
    }
}

#[test]
fn equation_lines_stay_in_their_quote_and_list_item() {
    let math = equation("a \\\\\nb");
    assert_eq!(
        convert_page("", &callout(&format!("<p>Title</p>{math}<p>after</p>"))),
        "> [!important] Title\n>\n> $$a \\\\  \n> b$$\n>\n> after"
    );
    assert_eq!(
        convert_page("", &format!("<ul><li>item{math}</li></ul><p>after</p>")),
        "- item\n\n  $$a \\\\  \n  b$$\n\nafter"
    );
    assert_eq!(convert_page("", &math), "$$a \\\\  \nb$$");
}

#[test]
fn link_lists_in_the_property_table_keep_every_entry() {
    let link = |name: &str| format!("<a href=\"https://example.com/{name}\">{name}</a>");
    let files = format!("{}, {}{}", link("a.pdf"), link("b.pdf"), link("c.pdf"));
    assert_eq!(
        convert_page(&row("file", &files), ""),
        "---\nP:\n  - https://example.com/a.pdf\n  - https://example.com/b.pdf\n  - https://example.com/c.pdf\n---\n"
    );
}

#[test]
fn toggle_headings_keep_links_and_code() {
    let body = "<details open=\"\"><summary style=\"font-weight:600;font-size:1.5em\">See <a href=\"https://example.com/x\">the <strong>page</strong></a> and<br/><code>#code</code></summary><p>text</p></details>";
    assert_eq!(
        convert_page("", body),
        "## See [the **page**](https://example.com/x) and `#code`\n\ntext"
    );
}

#[test]
fn text_properties_keep_their_line_breaks() {
    let markdown = convert_page(&row("text", "one<br/>two<br/>"), "");
    let (map, _) = crate::util::parse_front_matter_block(&markdown).unwrap();
    assert_eq!(map["P"], "one\ntwo");
}
