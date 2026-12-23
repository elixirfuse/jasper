//! Workspace discovery: turn `POST /search` results into the importable
//! top-level items (port of the reference `discovery.ts`).
//!
//! The reference shows the tree in a picker; the crate either imports
//! every top-level item or, when the host passes a root id via
//! `format_options`, just that item. Inline databases (parented by a
//! block) and pages parented by blocks are dropped, along with the rows
//! of a dropped database — the same filtering the picker applies.

use serde_json::{Value, Value as Json};
use std::collections::{HashMap, HashSet};

use super::model;

/// One discovered item: a page or a data source (database).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotionItem {
    pub id: String,
    pub title: String,
    /// `true` for a data source (a database), `false` for a page.
    pub is_database: bool,
    /// Parent page/data-source id, or `None` for workspace-level items.
    pub parent_id: Option<String>,
    /// Its parent is one of the dropped items (a page inside a column, say),
    /// which imports with the page that holds it.
    pub parent_dropped: bool,
}

/// Filter the raw search results down to importable items.
///
/// Items parented by a block (inline databases, pages inside synced
/// blocks) are dropped, and so are the rows/children of a dropped item.
/// Orphans — a parent that the integration was never shared with — stand
/// on their own rather than vanishing.
pub fn collect_items(raw: &[Json]) -> Vec<NotionItem> {
    // Items held by a block are out of scope, and so is anything under them.
    let mut filtered_ids: HashSet<String> = HashSet::new();
    for item in raw {
        let id = model::string_of(item, "id");
        let is_data_source = item.get("object").and_then(Value::as_str) == Some("data_source");
        let parent = parent_object(item, is_data_source);
        if parent.get("type").and_then(Value::as_str) == Some("block_id") {
            filtered_ids.insert(id);
        }
    }

    let mut items: Vec<NotionItem> = Vec::new();
    for item in raw {
        let id = model::string_of(item, "id");
        if filtered_ids.contains(&id) {
            continue;
        }
        let is_data_source = item.get("object").and_then(Value::as_str) == Some("data_source");
        let parent = parent_object(item, is_data_source);
        let parent_type = parent.get("type").and_then(Value::as_str).unwrap_or("");

        // A child of a dropped item is dropped with it.
        match (is_data_source, parent_type) {
            (true, "page_id") => {
                let parent_page = model::string_of(parent, "page_id");
                if filtered_ids.contains(&parent_page) {
                    continue;
                }
            }
            (false, "data_source_id") => {
                let source = model::string_of(parent, "data_source_id");
                if filtered_ids.contains(&source) {
                    continue;
                }
            }
            _ => {}
        }

        if !matches!(
            item.get("object").and_then(Value::as_str),
            Some("page") | Some("data_source")
        ) {
            continue;
        }

        let default_title = if is_data_source {
            "Untitled Database"
        } else {
            "Untitled"
        };
        let parent_id = extract_parent_id(parent);
        items.push(NotionItem {
            id,
            title: model::item_title(item, default_title),
            is_database: is_data_source,
            parent_id,
            parent_dropped: false,
        });
    }

    let found: HashSet<String> = raw.iter().map(|i| model::string_of(i, "id")).collect();
    let kept: HashSet<String> = items.iter().map(|i| i.id.clone()).collect();
    for item in &mut items {
        item.parent_dropped = item
            .parent_id
            .as_ref()
            .is_some_and(|parent| found.contains(parent) && !kept.contains(parent));
    }
    items
}

/// Data sources carry their parent under `database_parent`; pages under
/// `parent`.
fn parent_object(item: &Json, is_data_source: bool) -> &Json {
    let key = if is_data_source {
        "database_parent"
    } else {
        "parent"
    };
    item.get(key).unwrap_or(&Json::Null)
}

fn extract_parent_id(parent: &Json) -> Option<String> {
    match parent.get("type").and_then(Value::as_str) {
        Some("page_id") => parent
            .get("page_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("data_source_id") => parent
            .get("data_source_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        Some("database_id") => parent
            .get("database_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        _ => None,
    }
}

/// Group items into top-level selections and their descendants.
///
/// An item is top-level when its parent is the workspace, or when its
/// parent was not among the results (orphan). Sorted by title for stable
/// runs, with the children of dropped items last: by then the page that
/// holds the dropped parent has usually imported them in their place, and
/// only the ones nothing led to are left for the root.
pub fn top_level_items(items: &[NotionItem]) -> Vec<&NotionItem> {
    let known: HashSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
    let mut roots: Vec<&NotionItem> = items
        .iter()
        .filter(|item| match &item.parent_id {
            None => true,
            Some(parent) => !known.contains(parent.as_str()),
        })
        .collect();
    roots.sort_by_key(|a| (a.parent_dropped, a.title.to_lowercase()));
    roots
}

/// Descendants of `root_id` (children whose ancestors chain to it), used
/// to seed the progress total when importing a single root.
pub fn descendant_ids(items: &[NotionItem], root_id: &str) -> Vec<String> {
    let by_parent: HashMap<&str, Vec<&str>> = {
        let mut map: HashMap<&str, Vec<&str>> = HashMap::new();
        for item in items {
            if let Some(parent) = &item.parent_id {
                map.entry(parent.as_str()).or_default().push(&item.id);
            }
        }
        map
    };
    let mut out = Vec::new();
    let mut stack = vec![root_id.to_string()];
    while let Some(current) = stack.pop() {
        if let Some(children) = by_parent.get(current.as_str()) {
            for child in children {
                out.push((*child).to_string());
                stack.push((*child).to_string());
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn page(id: &str, title: &str, parent: Json) -> Json {
        json!({
            "object": "page",
            "id": id,
            "parent": parent,
            "properties": { "title": { "type": "title", "title": [
                { "type": "text", "text": { "content": title }, "plain_text": title }
            ] } }
        })
    }

    fn data_source(id: &str, title: &str, parent: Json) -> Json {
        json!({
            "object": "data_source",
            "id": id,
            "database_parent": parent,
            "title": [{ "type": "text", "text": { "content": title }, "plain_text": title }]
        })
    }

    #[test]
    fn workspace_items_are_top_level() {
        let raw = vec![
            page(
                "p1",
                "Getting started",
                json!({ "type": "workspace", "workspace": true }),
            ),
            page(
                "p2",
                "Nested",
                json!({ "type": "page_id", "page_id": "p1" }),
            ),
            data_source(
                "d1",
                "Reading list",
                json!({ "type": "workspace", "workspace": true }),
            ),
        ];
        let items = collect_items(&raw);
        assert_eq!(items.len(), 3);
        let roots = top_level_items(&items);
        let ids: Vec<&str> = roots.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, vec!["p1", "d1"]);
    }

    #[test]
    fn block_parented_items_are_dropped_with_their_children() {
        let raw = vec![
            data_source(
                "d1",
                "Inline database",
                json!({ "type": "block_id", "block_id": "b1" }),
            ),
            page(
                "p1",
                "Row",
                json!({ "type": "data_source_id", "data_source_id": "d1", "database_id": "db1" }),
            ),
            page(
                "p2",
                "In a block",
                json!({ "type": "block_id", "block_id": "b2" }),
            ),
            page(
                "p3",
                "Kept",
                json!({ "type": "workspace", "workspace": true }),
            ),
        ];
        let items = collect_items(&raw);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, "p3");
    }

    #[test]
    fn orphans_stand_alone() {
        let raw = vec![page(
            "p1",
            "An orphan",
            json!({ "type": "page_id", "page_id": "not-shared" }),
        )];
        let items = collect_items(&raw);
        assert_eq!(items.len(), 1);
        assert_eq!(top_level_items(&items).len(), 1);
    }

    #[test]
    fn untitled_items_get_defaults() {
        let raw = vec![
            json!({
                "object": "page",
                "id": "p1",
                "parent": { "type": "workspace", "workspace": true },
                "properties": { "title": { "type": "title", "title": [] } }
            }),
            json!({
                "object": "data_source",
                "id": "d1",
                "database_parent": { "type": "workspace", "workspace": true },
                "title": []
            }),
        ];
        let items = collect_items(&raw);
        assert_eq!(items[0].title, "Untitled");
        assert_eq!(items[1].title, "Untitled Database");
    }

    #[test]
    fn descendants_walk_the_chain() {
        let raw = vec![
            page(
                "p1",
                "Root",
                json!({ "type": "workspace", "workspace": true }),
            ),
            page("p2", "Child", json!({ "type": "page_id", "page_id": "p1" })),
            page(
                "p3",
                "Grandchild",
                json!({ "type": "page_id", "page_id": "p2" }),
            ),
            page(
                "p4",
                "Other",
                json!({ "type": "workspace", "workspace": true }),
            ),
        ];
        let items = collect_items(&raw);
        let mut descendants = descendant_ids(&items, "p1");
        descendants.sort();
        assert_eq!(descendants, vec!["p2", "p3"]);
    }
}
