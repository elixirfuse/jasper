//! Notion rich text to markdown: annotations, links, and inline mentions.
//!
//! Page and database mentions cannot be linked yet (their notes may not
//! exist when the text is converted), so they become `[[TYPE:id]]`
//! placeholders that the post-import passes rewrite into real links once
//! every selected item is in the vault.

use serde_json::{Value, Value as Json};

use super::model;

/// What a conversion needs to render rich text. Placeholder mentions must
/// be recorded so the post pass knows which files carry them.
pub(crate) trait MentionSink {
    /// Record a page or database id a mention points at, with the markdown
    /// that stands in for the link when the target is not imported.
    fn record_mention(&self, id: &str, fallback: &str);
}

/// Render a rich-text array to markdown with formatting applied.
pub(crate) fn convert_rich_text(rich: &[Json], mentions: Option<&dyn MentionSink>) -> String {
    rich.iter()
        .map(|item| convert_item(item, mentions))
        .collect()
}

fn convert_item(item: &Json, mentions: Option<&dyn MentionSink>) -> String {
    let item_type = item.get("type").and_then(Value::as_str).unwrap_or("text");
    let mut text = match item_type {
        "text" => model::string_of(item, "plain_text"),
        "mention" => convert_mention(item, mentions),
        "equation" => {
            let expression = model::object_of(item, "equation");
            let expression = model::string_of(expression, "expression");
            format!("${}$", expression.trim())
        }
        _ => model::string_of(item, "plain_text"),
    };

    // Annotations (inline styles); equations render as math already.
    // Markers next to a space do not open or close emphasis, and Notion
    // includes the space typed after a styled word, so the outer whitespace
    // stays outside of them.
    let content = text.trim().to_string();
    if content.is_empty() {
        return text;
    }
    if item_type != "equation" {
        let lead = text[..text.len() - text.trim_start().len()].to_string();
        let tail = text[text.trim_end().len()..].to_string();
        text = content;
        let annotations = model::object_of(item, "annotations");
        let flag = |key: &str| {
            annotations
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        // Innermost: a marker inside a code span is literal text.
        if flag("code") {
            text = code_span(&text);
        }
        if flag("bold") {
            text = format!("**{text}**");
        }
        if flag("italic") {
            text = format!("*{text}*");
        }
        if flag("strikethrough") {
            text = format!("~~{text}~~");
        }
        if flag("underline") {
            text = format!("<u>{text}</u>");
        }
        if model::string_of(annotations, "color").contains("background") {
            text = format!("=={text}==");
        }
        text = format!("{lead}{text}{tail}");
    }

    // External links wrap the styled text.
    if item_type != "mention" {
        if let Some(href) = item
            .get("href")
            .and_then(Value::as_str)
            .filter(|h| !h.is_empty())
        {
            text = format!("[{text}]({href})");
        }
    }

    text
}

/// A code span whose fence is longer than any backtick run inside it.
fn code_span(text: &str) -> String {
    let longest = longest_backtick_run(text);
    let fence = "`".repeat(longest + 1);
    // A space keeps a backtick at either end apart from the fence; the
    // renderer strips it again.
    let pad = if longest > 0 { " " } else { "" };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// Length of the longest run of backticks in `text`.
pub(crate) fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// A page or database mention: a placeholder for the post pass, recorded
/// with the title and link Notion sent, which is all there is to show when
/// the target was not shared or not imported.
fn page_mention(kind: &str, id: &str, item: &Json, mentions: Option<&dyn MentionSink>) -> String {
    let title = match model::string_of(item, "plain_text") {
        t if t.trim().is_empty() => "Untitled".to_string(),
        t => t,
    };
    let href = model::string_of(item, "href");
    let fallback = if href.is_empty() {
        title
    } else {
        let label = title.replace('[', "\\[").replace(']', "\\]");
        format!("[{label}]({href})")
    };
    if id.is_empty() {
        return fallback;
    }
    if let Some(sink) = mentions {
        sink.record_mention(id, &fallback);
    }
    placeholder(kind, id)
}

fn convert_mention(item: &Json, mentions: Option<&dyn MentionSink>) -> String {
    let mention = model::object_of(item, "mention");
    if mention.is_null() {
        return model::string_of(item, "plain_text");
    }
    let mention_type = model::string_of(mention, "type");
    match mention_type.as_str() {
        "database" => {
            let id = model::string_of(model::object_of(mention, "database"), "id");
            page_mention("NOTION_DB", &id, item, mentions)
        }
        "page" => {
            let id = model::string_of(model::object_of(mention, "page"), "id");
            page_mention("NOTION_PAGE", &id, item, mentions)
        }
        "date" => {
            let date = model::object_of(mention, "date");
            let start = model::string_of(date, "start");
            if start.is_empty() {
                return "  ".to_string();
            }
            let end = model::string_of(date, "end");
            let text = if end.is_empty() {
                start
            } else {
                format!("{start} → {end}")
            };
            format!(" {text} ")
        }
        "link_mention" => {
            let link = model::object_of(mention, "link_mention");
            let url = model::string_of(link, "href");
            let title = {
                let t = model::string_of(link, "title");
                if t.is_empty() {
                    let plain = model::string_of(item, "plain_text");
                    if plain.is_empty() {
                        url.clone()
                    } else {
                        plain
                    }
                } else {
                    t
                }
            };
            format!("[{title}]({url})")
        }
        "user" => {
            let user = model::object_of(mention, "user");
            if !user.is_null() {
                let name = {
                    let n = model::string_of(user, "name");
                    if n.is_empty() {
                        model::string_of(item, "plain_text")
                    } else {
                        n
                    }
                };
                if user.get("type").and_then(Value::as_str) == Some("person") {
                    if let Some(email) = model::object_of(user, "person")
                        .get("email")
                        .and_then(Value::as_str)
                    {
                        return format!(" [{name}](mailto:{email}) ");
                    }
                }
                return format!(" {name} ");
            }
            let plain = model::string_of(item, "plain_text");
            format!(" {plain} ")
        }
        _ => {
            let plain = model::string_of(item, "plain_text");
            format!(" {plain} ")
        }
    }
}

/// `[[TYPE:id]]`, the wiki-link-style placeholder shape shared with the
/// post-import passes.
pub fn placeholder(kind: &str, id: &str) -> String {
    format!("[[{kind}:{id}]]")
}

/// Pull every id out of `[[TYPE:id]]` placeholders of one kind, in order.
pub fn extract_placeholder_ids(content: &str, kind: &str) -> Vec<String> {
    let open = format!("[[{kind}:");
    let mut ids = Vec::new();
    let mut rest = content;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(close) = after.find("]]") else {
            break;
        };
        let id = &after[..close];
        if id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') && !id.is_empty() {
            ids.push(id.to_string());
        }
        rest = &after[close + 2..];
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(content: &str) -> Json {
        serde_json::json!({
            "type": "text",
            "text": { "content": content },
            "plain_text": content,
            "annotations": { "bold": false, "italic": false, "strikethrough": false, "underline": false, "code": false, "color": "default" },
            "href": null
        })
    }

    #[test]
    fn plain_text_joins() {
        let rich = vec![text("Hello, "), text("world")];
        assert_eq!(convert_rich_text(&rich, None), "Hello, world");
        assert_eq!(convert_rich_text(&[], None), "");
    }

    #[test]
    fn annotations_apply() {
        let mut item = text("bold");
        item["annotations"]["bold"] = serde_json::Value::Bool(true);
        item["annotations"]["color"] = serde_json::Value::String("yellow_background".into());
        // The reference applies highlight last, so it wraps the bold run.
        assert_eq!(convert_rich_text(&[item], None), "==**bold**==");
    }

    #[test]
    fn links_wrap_annotations() {
        let mut item = text("link");
        item["href"] = serde_json::Value::String("https://example.com".into());
        assert_eq!(
            convert_rich_text(&[item], None),
            "[link](https://example.com)"
        );
    }

    #[test]
    fn inline_equation() {
        let item = serde_json::json!({
            "type": "equation",
            "equation": { "expression": " E=mc^2 " }
        });
        assert_eq!(convert_rich_text(&[item], None), "$E=mc^2$");
    }

    #[test]
    fn date_mention_renders_range() {
        let item = serde_json::json!({
            "type": "mention",
            "mention": { "type": "date", "date": { "start": "2024-06-01", "end": "2024-06-05" } },
            "plain_text": "June"
        });
        assert_eq!(
            convert_rich_text(&[item], None),
            " 2024-06-01 → 2024-06-05 "
        );
    }

    #[test]
    fn user_mention_with_email() {
        let item = serde_json::json!({
            "type": "mention",
            "mention": { "type": "user", "user": { "type": "person", "name": "Ada", "person": { "email": "a@b.c" } } },
            "plain_text": "@Ada"
        });
        assert_eq!(convert_rich_text(&[item], None), " [Ada](mailto:a@b.c) ");
    }

    #[derive(Default)]
    struct Collector(std::cell::RefCell<Vec<String>>);
    impl MentionSink for Collector {
        fn record_mention(&self, id: &str, fallback: &str) {
            self.0.borrow_mut().push(format!("{id}={fallback}"));
        }
    }

    #[test]
    fn page_mention_becomes_placeholder() {
        let item = serde_json::json!({
            "type": "mention",
            "mention": { "type": "page", "page": { "id": "abc-123" } },
            "plain_text": "A page"
        });
        let sink = Collector::default();
        let markdown = convert_rich_text(&[item], Some(&sink));
        assert_eq!(markdown, "[[NOTION_PAGE:abc-123]]");
        assert_eq!(sink.0.into_inner(), vec!["abc-123=A page"]);
    }

    #[test]
    fn a_mention_keeps_its_title_and_link_as_a_fallback() {
        let mut item = serde_json::json!({
            "type": "mention",
            "mention": { "type": "database", "database": { "id": "abc-123" } },
            "plain_text": "Plan [b]",
            "href": "https://www.notion.so/abc123"
        });
        let sink = Collector::default();
        convert_rich_text(&[item.clone()], Some(&sink));
        assert_eq!(
            sink.0.into_inner(),
            vec!["abc-123=[Plan \\[b\\]](https://www.notion.so/abc123)"]
        );
        // Without an id there is nothing to resolve later.
        item["mention"]["database"] = serde_json::json!({});
        assert_eq!(
            convert_rich_text(&[item], None),
            "[Plan \\[b\\]](https://www.notion.so/abc123)"
        );
    }

    #[test]
    fn markers_wrap_words_and_code_is_innermost() {
        let styled = |content: &str, keys: &[&str]| {
            let mut item = text(content);
            for key in keys {
                item["annotations"][*key] = serde_json::Value::Bool(true);
            }
            item
        };
        let md = |items: &[Json]| convert_rich_text(items, None);
        assert_eq!(md(&[styled("code", &["bold", "code"])]), "**`code`**");
        assert_eq!(
            md(&[styled("Bold ", &["bold"]), text("then")]),
            "**Bold** then"
        );
        assert_eq!(md(&[styled(" a ", &["italic", "code"])]), " *`a`* ");
        assert_eq!(md(&[styled("  ", &["bold", "code"])]), "  ");
        assert_eq!(md(&[styled("a`b", &["code"])]), "`` a`b ``");
        assert_eq!(md(&[styled("``", &["code"])]), "``` `` ```");
    }

    #[test]
    fn placeholder_roundtrip() {
        let content = "before [[NOTION_PAGE:abc-def-123]] middle [[NOTION_DB:ef01]] after";
        assert_eq!(
            extract_placeholder_ids(content, "NOTION_PAGE"),
            vec!["abc-def-123"]
        );
        assert_eq!(extract_placeholder_ids(content, "NOTION_DB"), vec!["ef01"]);
        assert!(extract_placeholder_ids("no placeholders", "NOTION_PAGE").is_empty());
    }
}
