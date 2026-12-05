//! Per-vault bookmarks: `.jasper/bookmarks.json`, Obsidian's `bookmarks.json`
//! shape (`{"items": [{"type": "file", "path": "...", "ctime": 0}, ...]}`).
//!
//! The file is untrusted synced input, so loading sanitizes instead of
//! trusting it: size-capped read, item-count cap, nesting-depth cap on
//! `group` items (a recursive walk over attacker-shaped JSON must not blow the
//! stack), and every item must be an object carrying a string `type`. Unknown
//! item types (Obsidian also writes `graph`/`url`) pass through untouched so a
//! round-trip through Jasper never deletes another app's bookmarks; the
//! frontend renders only the types it understands.

use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};
use crate::plugins::read_capped;

/// Max bookmark items across all groups. Far beyond any real use; bounds
/// memory and render cost for a hostile file.
pub const MAX_BOOKMARK_ITEMS: usize = 5_000;
/// Max `group` nesting. Obsidian UI allows nesting; 8 is generous and keeps
/// the sanitizer's recursion trivially bounded.
pub const MAX_GROUP_DEPTH: usize = 8;

pub fn bookmarks_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR).join("bookmarks.json")
}

/// Load and sanitize `.jasper/bookmarks.json`. Missing/corrupt reads as empty.
pub fn load_bookmarks(root: &Path) -> Vec<Value> {
    let Some(raw) = read_capped(&bookmarks_path(root)) else {
        return Vec::new();
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(Value::Object(mut obj)) => match obj.remove("items") {
            Some(Value::Array(items)) => sanitize_items(items),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Sanitize then atomically write. The frontend is trusted-ish, but running
/// the same sanitizer on save keeps the on-disk file inside the load caps so
/// a save -> load round-trip is lossless.
pub fn save_bookmarks(root: &Path, items: Vec<Value>) -> Result<(), SettingsError> {
    let mut doc = Map::new();
    doc.insert("items".into(), Value::Array(sanitize_items(items)));
    let json = serde_json::to_string_pretty(&Value::Object(doc))?;
    atomic_write_json(&bookmarks_path(root), &json)
}

pub fn sanitize_items(items: Vec<Value>) -> Vec<Value> {
    let mut budget = MAX_BOOKMARK_ITEMS;
    sanitize_level(items, 0, &mut budget)
}

fn sanitize_level(items: Vec<Value>, depth: usize, budget: &mut usize) -> Vec<Value> {
    let mut out = Vec::new();
    for item in items {
        if *budget == 0 {
            break;
        }
        let Value::Object(mut obj) = item else {
            continue;
        };
        let Some(kind) = obj.get("type").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        *budget -= 1;
        if kind == "group" {
            let children = match obj.remove("items") {
                // Too deep: keep the group but drop its children rather than
                // recursing further.
                Some(Value::Array(c)) if depth + 1 < MAX_GROUP_DEPTH => {
                    sanitize_level(c, depth + 1, budget)
                }
                _ => Vec::new(),
            };
            obj.insert("items".into(), Value::Array(children));
        }
        out.push(Value::Object(obj));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn drops_non_objects_and_typeless_items() {
        let items = vec![
            json!(1),
            json!({"path": "a.md"}),
            json!({"type": "file", "path": "a.md"}),
        ];
        assert_eq!(
            sanitize_items(items),
            vec![json!({"type": "file", "path": "a.md"})]
        );
    }

    #[test]
    fn unknown_types_pass_through() {
        let items = vec![json!({"type": "graph", "title": "g"})];
        assert_eq!(sanitize_items(items.clone()), items);
    }

    #[test]
    fn caps_total_items() {
        let items: Vec<Value> = (0..MAX_BOOKMARK_ITEMS + 10)
            .map(|i| json!({"type": "file", "path": format!("{i}.md")}))
            .collect();
        assert_eq!(sanitize_items(items).len(), MAX_BOOKMARK_ITEMS);
    }

    #[test]
    fn caps_group_depth() {
        let mut v = json!({"type": "file", "path": "leaf.md"});
        for _ in 0..(MAX_GROUP_DEPTH + 5) {
            v = json!({"type": "group", "title": "g", "items": [v]});
        }
        let out = sanitize_items(vec![v]);
        let mut depth = 0;
        let mut cur = &out[0];
        while let Some(Value::Array(c)) = cur.get("items") {
            if c.is_empty() {
                break;
            }
            depth += 1;
            cur = &c[0];
        }
        assert!(depth < MAX_GROUP_DEPTH);
    }

    #[test]
    fn save_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();
        let items = vec![
            json!({"type": "file", "path": "a.md", "ctime": 1}),
            json!({"type": "group", "title": "G", "items": [{"type": "search", "query": "x"}]}),
        ];
        save_bookmarks(dir.path(), items.clone()).unwrap();
        assert_eq!(load_bookmarks(dir.path()), items);
    }

    #[test]
    fn corrupt_file_reads_empty() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();
        std::fs::write(bookmarks_path(dir.path()), "{not json").unwrap();
        assert!(load_bookmarks(dir.path()).is_empty());
    }
}
