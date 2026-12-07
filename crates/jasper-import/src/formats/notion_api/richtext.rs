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
    /// Record a page or database id a mention points at.
    fn record_mention(&self, id: &str);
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
    if item_type != "equation" {
        let annotations = model::object_of(item, "annotations");
        let flag = |key: &str| {
            annotations
                .get(key)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        if flag("bold") {
            text = format!("**{text}**");
        }
        if flag("italic") {
            text = format!("*{text}*");
        }
        if flag("code") {
            text = format!("`{text}`");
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

fn convert_mention(item: &Json, mentions: Option<&dyn MentionSink>) -> String {
    let mention = model::object_of(item, "mention");
    if mention.is_null() {
        return model::string_of(item, "plain_text");
    }
    let mention_type = model::string_of(mention, "type");
    match mention_type.as_str() {
        "database" => {
            let id = model::string_of(model::object_of(mention, "database"), "id");
            if let Some(sink) = mentions {
                sink.record_mention(&id);
            }
            placeholder("NOTION_DB", &id)
        }
        "page" => {
            let id = model::string_of(model::object_of(mention, "page"), "id");
            if let Some(sink) = mentions {
                sink.record_mention(&id);
            }
            placeholder("NOTION_PAGE", &id)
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
        fn record_mention(&self, id: &str) {
            self.0.borrow_mut().push(id.to_string());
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
        assert_eq!(sink.0.into_inner(), vec!["abc-123"]);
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
