use std::collections::HashMap;

use serde::Serialize;
use tauri::State;

use super::helpers::{with_cache, with_root};
use crate::bases::filter::{compile_filter_node, eval_compiled};
use crate::bases::{parse_base, resolve_property_value, FilterNode};
use crate::{fsio, AppState, VaultError};

/// One row in a `.base` query result: the matched file's vault-relative
/// path and frontmatter (enough for the frontend table view to render
/// columns per `view.order`).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BaseQueryRow {
    pub path: String,
    pub frontmatter: HashMap<String, String>,
}

/// Full `.base` query response: the selected view's name and column order
/// (for the frontend table renderer's header row) alongside the matched
/// rows. `columns` falls back to the sorted union of every matched row's
/// frontmatter keys when the view has no explicit `order[]` — a `.base`
/// file is not required to list columns, and an empty header is worse than
/// a best-effort one.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BaseQueryResult {
    pub view_name: String,
    pub columns: Vec<String>,
    pub rows: Vec<BaseQueryRow>,
}

/// Parse a `.base` file at `rel` and evaluate its selected view's filters
/// (ANDed with the top-level `filters`, matching Obsidian's
/// `uY.and(global, view.filters)` — see the deep-dive card's pipeline)
/// against every indexed file's frontmatter. Returns matching rows sorted
/// by path, with `view.limit` applied if set. `view` selects by name;
/// omitted or unmatched-by-name falls back to the first view (matching
/// `.base` files with a single implicit view). Formula-derived
/// columns/summaries, `groupBy`, and `sort` are follow-on scope (the
/// formula AST evaluator is a separate slice of this card) — this command
/// is filter evaluation only.
#[tauri::command]
pub fn query_base(
    rel: String,
    view: Option<String>,
    state: State<AppState>,
) -> Result<BaseQueryResult, VaultError> {
    let text = with_root(&state, |root| fsio::read_file_at(root, &rel))?;
    let schema = parse_base(&text)?;
    let selected = view
        .as_deref()
        .and_then(|name| schema.views.iter().find(|v| v.name == name))
        .or_else(|| schema.views.first())
        .ok_or(VaultError::NotFound)?;
    let view_name = selected.name.clone();
    let view_order = selected.order.clone();

    let combined: Option<FilterNode> = match (&schema.filters, &selected.filters) {
        (Some(global), Some(view)) => Some(FilterNode::And(vec![global.clone(), view.clone()])),
        (Some(global), None) => Some(global.clone()),
        (None, Some(view)) => Some(view.clone()),
        (None, None) => None,
    };
    let limit = selected.limit;

    // Parse/validate every filter leaf ONCE, up front — not per file. A
    // genuinely unparseable leaf (or invalid regex) errors here, before the
    // per-file loop, preserving the old "unparseable leaf errors the query"
    // behavior without re-parsing on every file.
    let compiled = match &combined {
        Some(node) => Some(compile_filter_node(node)?),
        None => None,
    };

    let mut rows = with_cache(&state, |cache| {
        let empty: HashMap<String, String> = HashMap::new();
        let mut out = Vec::new();
        for (path, file_meta) in &cache.files {
            // Evaluate against a BORROW of the cached frontmatter; only clone
            // into a row on a match (non-matches never allocate).
            let frontmatter = cache
                .meta
                .get(&file_meta.hash)
                .and_then(|m| m.frontmatter.as_ref())
                .unwrap_or(&empty);
            let matched = match &compiled {
                Some(node) => eval_compiled(node, path, frontmatter)?,
                None => true,
            };
            if matched {
                out.push(BaseQueryRow {
                    path: path.clone(),
                    frontmatter: frontmatter.clone(),
                });
            }
        }
        Ok(out)
    })?;

    rows.sort_by(|a, b| a.path.cmp(&b.path));

    // Derive the column set from the FULL matched row set BEFORE applying
    // `view.limit`: truncating first would drop the frontmatter keys of later
    // rows from the no-order fallback union, silently shrinking the header.
    let columns = if !view_order.is_empty() {
        view_order
    } else {
        rows.iter()
            .flat_map(|r| r.frontmatter.keys().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    };

    if let Some(limit) = limit {
        rows.truncate(limit);
    }

    // Resolve `file.*` pseudo-field columns into each row's frontmatter under
    // the exact column key, so the frontend's `row.frontmatter[col]` lookup
    // finds them (frontmatter carries no `file.name`/`file.path`/etc. key).
    project_file_columns(&mut rows, &columns);

    Ok(BaseQueryResult {
        view_name,
        columns,
        rows,
    })
}

/// Resolve EVERY column through [`resolve_property_value`] and store it under
/// the exact column key. `file.*` pseudo-fields compute from the row's path;
/// `note.*`/bare columns read from frontmatter. Routing both through the
/// shared accessor ensures `note.*` columns (whose key carries the `note.`
/// prefix the frontend looks up) populate instead of rendering blank —
/// previously the `file.*`-only gate skipped them.
fn project_file_columns(rows: &mut [BaseQueryRow], columns: &[String]) {
    for row in rows.iter_mut() {
        for col in columns {
            if let Some(val) = resolve_property_value(col, &row.path, &row.frontmatter) {
                row.frontmatter.insert(col.clone(), val);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_file_columns_fills_file_and_note_columns() {
        let mut rows = vec![BaseQueryRow {
            path: "notes/sub/Foo.md".to_string(),
            frontmatter: HashMap::from([("status".to_string(), "active".to_string())]),
        }];
        let columns = vec![
            "file.name".to_string(),
            "file.folder".to_string(),
            "note.status".to_string(),
            "status".to_string(),
            "missing".to_string(),
        ];
        project_file_columns(&mut rows, &columns);
        let fm = &rows[0].frontmatter;
        assert_eq!(fm.get("file.name").map(String::as_str), Some("Foo"));
        assert_eq!(fm.get("file.folder").map(String::as_str), Some("notes/sub"));
        // `note.*` column resolves to the underlying frontmatter key and is
        // stored under the exact column key the frontend looks up (the bug:
        // the old file.*-only gate skipped it, leaving note.* columns blank).
        assert_eq!(fm.get("note.status").map(String::as_str), Some("active"));
        // Bare column re-inserts its frontmatter value (idempotent).
        assert_eq!(fm.get("status").map(String::as_str), Some("active"));
        // A missing property inserts nothing.
        assert!(!fm.contains_key("missing"));
    }
}
