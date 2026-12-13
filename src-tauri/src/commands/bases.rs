use crate::session::Session;
use std::collections::HashMap;

use serde::Serialize;

use super::helpers::{with_cache_read, with_root};
use crate::bases::filter::{compile_filter_node, eval_compiled};
use crate::bases::formula::FormulaContext;
use crate::bases::{parse_base, resolve_property_value, FilterNode, SortSpec};
use crate::{fsio, VaultError};

mod group;
mod write;
use group::group_and_summarise;
pub use write::*;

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
/// rows, optionally grouped and with summary values. When the view has no
/// `groupBy`, rows are returned flat in `rows` and `groups` is empty.
/// When `groupBy` is set, rows are nested inside `groups` and the top-level
/// `rows` is empty.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BaseQueryResult {
    pub view_name: String,
    pub columns: Vec<String>,
    pub rows: Vec<BaseQueryRow>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<BaseQueryGroup>,
    /// The view's layout type ("table", "card", "list") — the frontend
    /// dispatches the renderer based on this field.
    #[serde(default = "default_view_type")]
    pub view_type: String,
    /// Matched-row count BEFORE `view.limit` truncation, so the frontend can
    /// show "Showing X of Y" when the limit hides rows.
    pub total_rows: usize,
    /// The view's `groupBy` property (e.g. `status`, `note.status`,
    /// `file.folder`), so a Kanban drop knows which property to write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
}

#[allow(dead_code)]
fn default_view_type() -> String {
    "table".to_string()
}

/// One group in a grouped query: the group key value, the rows in this
/// group, and any computed summary values.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct BaseQueryGroup {
    pub key: String,
    pub rows: Vec<BaseQueryRow>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub summaries: HashMap<String, String>,
    /// True for the bucket of rows that have NO value for the group property
    /// (its `key` is the `(none)` placeholder, not a real value). A Kanban
    /// drop into it removes the property instead of writing "(none)".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub missing: bool,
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
pub async fn query_base(
    rel: String,
    view: Option<String>,
    state: Session,
) -> Result<BaseQueryResult, VaultError> {
    crate::commands::helpers::blocking(move || {
        let text = with_root(&state, |root| fsio::read_file_at(root, &rel))?;
        let schema = parse_base(&text).map_err(|e| VaultError::Bases(e.to_string()))?;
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
            Some(node) => {
                Some(compile_filter_node(node).map_err(|e| VaultError::Bases(e.to_string()))?)
            }
            None => None,
        };

        let mut rows = with_cache_read(&state, |cache| {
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
                    Some(node) => eval_compiled(node, path, frontmatter)
                        .map_err(|e| VaultError::Bases(e.to_string()))?,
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
            view_order.clone()
        } else {
            rows.iter()
                .flat_map(|r| r.frontmatter.keys().cloned())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect()
        };

        let total_rows = rows.len();

        // Resolve `file.*` pseudo-field columns into each row's frontmatter under
        // the exact column key, so the frontend's `row.frontmatter[col]` lookup
        // finds them (frontmatter carries no `file.name`/`file.path`/etc. key).
        project_file_columns(&mut rows, &columns);

        // Resolve `formula.*` columns by evaluating each row's frontmatter
        // against the schema's named formulas. This is done AFTER
        // project_file_columns so formulas that reference `file.*` pseudo-fields
        // (via the frontmatter) see the populated values.
        project_formula_columns(&mut rows, &columns, &schema.formulas);

        // ── Sort, then limit ──────────────────────────────────────
        // Limit AFTER sorting so `limit: N` keeps the top N by the view's sort
        // (it previously truncated the path-ordered set, then sorted the rest).
        apply_sort_and_limit(&mut rows, &selected.sort, limit);

        // ── Group & Summarise ─────────────────────────────────────
        let groups = if let Some(ref gb) = selected.group_by {
            group_and_summarise(
                &rows,
                gb,
                &selected.summaries,
                &schema.formulas,
                &view_order,
                &selected.group_order,
            )
        } else {
            Vec::new()
        };

        Ok(BaseQueryResult {
            view_name,
            columns,
            rows: if groups.is_empty() { rows } else { Vec::new() },
            groups,
            view_type: selected.view_type.clone(),
            total_rows,
            group_by: selected.group_by.as_ref().map(|g| g.property.clone()),
        })
    })
    .await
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

/// Resolve `formula.<name>` columns by evaluating each named formula against
/// the row's frontmatter. The formula name is extracted from the column key
/// (everything after `formula.`). A formula that errors or doesn't exist
/// resolves to the empty string (so the table cell renders blank rather than
/// an error message — a broken formula in one row shouldn't hide the whole
/// column).
fn project_formula_columns(
    rows: &mut [BaseQueryRow],
    columns: &[String],
    formulas: &HashMap<String, String>,
) {
    if formulas.is_empty() {
        return;
    }
    // Collect which formula names are referenced by columns.
    let formula_cols: Vec<&str> = columns
        .iter()
        .filter_map(|c| c.strip_prefix("formula."))
        .collect();
    if formula_cols.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        let ctx = FormulaContext::new(&row.frontmatter, formulas);
        // Collect results first to avoid borrowing frontmatter
        // immutably (for the context) while mutably inserting.
        let results: Vec<(String, String)> = formula_cols
            .iter()
            .map(|name| {
                let col_key = format!("formula.{name}");
                let val = ctx
                    .get_formula_value(name)
                    .ok()
                    .map(|v| v.display_string())
                    .unwrap_or_default();
                (col_key, val)
            })
            .collect();
        for (col_key, val) in results {
            row.frontmatter.insert(col_key, val);
        }
    }
}

// ── Sort ────────────────────────────────────────────────────

/// Sort by the view's sort specs, then keep the first `limit` rows.
fn apply_sort_and_limit(rows: &mut Vec<BaseQueryRow>, sort: &[SortSpec], limit: Option<usize>) {
    apply_sort(rows, sort);
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
}

fn apply_sort(rows: &mut [BaseQueryRow], sort: &[SortSpec]) {
    if sort.is_empty() {
        return;
    }
    rows.sort_by(|a, b| {
        for spec in sort {
            let va =
                resolve_property_value(&spec.property, &a.path, &a.frontmatter).unwrap_or_default();
            let vb =
                resolve_property_value(&spec.property, &b.path, &b.frontmatter).unwrap_or_default();
            let ord = va.cmp(&vb);
            if ord != std::cmp::Ordering::Equal {
                return if spec.direction.to_uppercase() == "DESC" {
                    ord.reverse()
                } else {
                    ord
                };
            }
        }
        std::cmp::Ordering::Equal
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bases::GroupBy;

    fn row(path: &str, kv: &[(&str, &str)]) -> BaseQueryRow {
        BaseQueryRow {
            path: path.to_string(),
            frontmatter: kv
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn limit_applies_after_sort() {
        let mut rows = vec![
            row("a.md", &[("rank", "1")]),
            row("b.md", &[("rank", "3")]),
            row("c.md", &[("rank", "2")]),
        ];
        let sort = [SortSpec {
            property: "rank".to_string(),
            direction: "DESC".to_string(),
        }];
        apply_sort_and_limit(&mut rows, &sort, Some(2));
        let paths: Vec<_> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, ["b.md", "c.md"]);
    }

    #[test]
    fn missing_values_group_separately_from_a_literal_none_value() {
        let rows = vec![
            row("a.md", &[("status", "todo")]),
            row("b.md", &[]),
            row("c.md", &[("status", "(none)")]),
            row("d.md", &[("status", "TODO")]),
        ];
        let gb = GroupBy {
            property: "status".to_string(),
            direction: "ASC".to_string(),
        };
        let groups = group_and_summarise(&rows, &gb, &HashMap::new(), &HashMap::new(), &[], &[]);
        let missing: Vec<_> = groups.iter().filter(|g| g.missing).collect();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].rows[0].path, "b.md");
        let literal = groups.iter().find(|g| !g.missing && g.key == "(none)");
        assert_eq!(literal.map(|g| g.rows.len()), Some(1));
        // Case-insensitive merge still applies to real values.
        let todo = groups.iter().find(|g| g.key.eq_ignore_ascii_case("todo"));
        assert_eq!(todo.map(|g| g.rows.len()), Some(2));
        // Serialized shape: `missing` only appears when true.
        let json = serde_json::to_value(&groups).unwrap();
        let flags: Vec<_> = json
            .as_array()
            .unwrap()
            .iter()
            .map(|g| g.get("missing").is_some())
            .collect();
        assert_eq!(flags.iter().filter(|f| **f).count(), 1);
    }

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
