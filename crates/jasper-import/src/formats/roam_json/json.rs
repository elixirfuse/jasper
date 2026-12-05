//! Accessors into one Roam export page or block (port of the reference
//! `models/roam-json.d.ts` shape). Export files carry Clojure-style
//! keyword keys in the wild (`:title`, `:block/string`), so every field
//! reads from both the plain and the keyword-spelled name.

use serde_json::Value;

/// The first present key of `keys`, as an object field.
fn get<'a>(value: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    value
        .as_object()
        .and_then(|object| keys.iter().find_map(|key| object.get(*key)))
}

fn string_of(value: Option<&Value>) -> Option<&str> {
    value.and_then(Value::as_str)
}

fn number_of(value: Option<&Value>) -> Option<i64> {
    value.and_then(Value::as_i64)
}

fn children_of(value: Option<&Value>) -> &[Value] {
    value
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Whether this JSON value is page-shaped enough to convert.
pub(crate) fn is_page(value: &Value) -> bool {
    value.is_object()
}

/// The page title.
pub(crate) fn page_title(page: &Value) -> Option<&str> {
    string_of(get(page, &["title", ":title", ":block/title"]))
}

/// The page's Roam uid.
pub(crate) fn page_uid(page: &Value) -> Option<&str> {
    string_of(get(page, &["uid", ":uid", ":block/uid"]))
}

/// The page's creation time, in Unix milliseconds.
pub(crate) fn page_create_time(page: &Value) -> Option<i64> {
    number_of(get(page, &["create-time", ":create-time", ":create/time"]))
}

/// The page's last edit time, in Unix milliseconds.
pub(crate) fn page_edit_time(page: &Value) -> Option<i64> {
    number_of(get(page, &["edit-time", ":edit-time", ":edit/time"]))
}

/// A block's text.
pub(crate) fn block_string(block: &Value) -> Option<&str> {
    string_of(get(block, &["string", ":string", ":block/string"]))
}

/// A block's Roam uid, when it has one.
pub(crate) fn block_uid(block: &Value) -> Option<&str> {
    string_of(get(block, &["uid", ":uid", ":block/uid"]))
}

/// A block's heading level (1-3 in practice; anything else is no heading).
pub(crate) fn block_heading(block: &Value) -> Option<i64> {
    number_of(get(block, &["heading", ":heading", ":block/heading"]))
}

/// A page's children.
pub(crate) fn page_children(page: &Value) -> &[Value] {
    children_of(get(page, &["children", ":children", ":block/children"]))
}

/// A block's children.
pub(crate) fn block_children(block: &Value) -> &[Value] {
    children_of(get(block, &["children", ":children", ":block/children"]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_plain_and_keyword_keys() {
        let plain = json!({"title": "A", "uid": "u1", "create-time": 1, "edit-time": 2,
            "children": [{"string": "b", "uid": "b1", "heading": 2}]});
        assert_eq!(page_title(&plain), Some("A"));
        assert_eq!(page_uid(&plain), Some("u1"));
        assert_eq!(page_create_time(&plain), Some(1));
        assert_eq!(page_edit_time(&plain), Some(2));
        assert_eq!(page_children(&plain).len(), 1);
        let block = &page_children(&plain)[0];
        assert_eq!(block_string(block), Some("b"));
        assert_eq!(block_uid(block), Some("b1"));
        assert_eq!(block_heading(block), Some(2));

        let keyword = json!({":title": "B", ":uid": "u2", ":children": [
            {":string": "c", ":block/children": [{":string": "d"}]},
        ]});
        assert_eq!(page_title(&keyword), Some("B"));
        assert_eq!(page_uid(&keyword), Some("u2"));
        let inner = &page_children(&keyword)[0];
        assert_eq!(block_string(inner), Some("c"));
        assert_eq!(block_children(inner).len(), 1);
        assert_eq!(block_uid(inner), None);
        assert!(is_page(&keyword));
    }

    #[test]
    fn missing_fields_are_none_or_empty() {
        let page = json!({"title": "A"});
        assert_eq!(page_uid(&page), None);
        assert!(page_children(&page).is_empty());
        assert_eq!(block_string(&page), None);
        assert_eq!(page_create_time(&page), None);
        assert_eq!(block_heading(&page), None);
    }
}
