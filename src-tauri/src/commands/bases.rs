use crate::session::Session;
use std::collections::HashMap;

use serde::Serialize;

use super::helpers::{with_cache_read, with_root};
use crate::bases::filter::{compile_filter_node, eval_compiled};
use crate::bases::formula::FormulaContext;
use crate::bases::{
    parse_base, resolve_property_value, BaseSchema, BaseView, FilterNode, SortKey, SortSpec,
};
use crate::{fsio, VaultError};

mod group;
mod write;
use group::{group_and_summarise, summary_call};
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

        let combined: Option<FilterNode> = match (&schema.filters, &selected.filters) {
            (Some(global), Some(view)) => Some(FilterNode::And(vec![global.clone(), view.clone()])),
            (Some(global), None) => Some(global.clone()),
            (None, Some(view)) => Some(view.clone()),
            (None, None) => None,
        };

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

        let rows = with_cache_read(&state, |cache| {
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

        Ok(shape_result(rows, &schema, selected))
    })
    .await
}

/// Everything `query_base` does once the matching rows are collected: project
/// columns, sort, limit, group and summarise. Kept free of session and cache
/// so it can be tested on plain rows.
fn shape_result(
    mut rows: Vec<BaseQueryRow>,
    schema: &BaseSchema,
    view: &BaseView,
) -> BaseQueryResult {
    rows.sort_by(|a, b| a.path.cmp(&b.path));

    // Derive the column set from the FULL matched row set BEFORE applying
    // `view.limit`: truncating first would drop the frontmatter keys of later
    // rows from the no-order fallback union, silently shrinking the header.
    let columns: Vec<String> = if !view.order.is_empty() {
        view.order.clone()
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

    // Resolve the `formula.*` values the view uses by evaluating each row's
    // frontmatter against the schema's named formulas. This is done AFTER
    // project_file_columns so formulas that reference `file.*` pseudo-fields
    // (via the frontmatter) see the populated values.
    project_formula_columns(&mut rows, &formula_names(view, &columns), &schema.formulas);

    // ── Sort, then limit ──────────────────────────────────────
    // Limit AFTER sorting so `limit: N` keeps the top N by the view's sort
    // (it previously truncated the path-ordered set, then sorted the rest).
    apply_sort_and_limit(&mut rows, &view.sort, view.limit);

    // ── Group & Summarise ─────────────────────────────────────
    let groups = if let Some(ref gb) = view.group_by {
        group_and_summarise(
            &rows,
            gb,
            &view.summaries,
            &schema.formulas,
            &view.order,
            &view.group_order,
        )
    } else {
        Vec::new()
    };

    BaseQueryResult {
        view_name: view.name.clone(),
        columns,
        rows: if groups.is_empty() { rows } else { Vec::new() },
        groups,
        view_type: view.view_type.clone(),
        total_rows,
        group_by: view.group_by.as_ref().map(|g| g.property.clone()),
    }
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

/// Names of the formulas `view` needs, each once: its columns, and also what it
/// sorts, groups or summarises by. Those read `formula.<name>` from the row, so
/// a formula that is not a visible column has to be computed for them too.
fn formula_names<'a>(view: &'a BaseView, columns: &'a [String]) -> Vec<&'a str> {
    let summaries = view.summaries.values();
    let used = (columns.iter().map(String::as_str))
        .chain(view.sort.iter().map(|s| s.property.as_str()))
        .chain(view.group_by.iter().map(|g| g.property.as_str()))
        .chain(summaries.filter_map(|expr| summary_call(expr).map(|(_, prop)| prop)));
    let names: std::collections::BTreeSet<&str> = used
        .filter_map(|prop| prop.trim().strip_prefix("formula."))
        .collect();
    names.into_iter().collect()
}

/// Store each formula in `names` on every row as `formula.<name>`, evaluated
/// against the row's frontmatter. A formula that errors or doesn't exist
/// resolves to the empty string (so the table cell renders blank rather than
/// an error message — a broken formula in one row shouldn't hide the whole
/// column).
fn project_formula_columns(
    rows: &mut [BaseQueryRow],
    names: &[&str],
    formulas: &HashMap<String, String>,
) {
    if formulas.is_empty() || names.is_empty() {
        return;
    }
    for row in rows.iter_mut() {
        let ctx = FormulaContext::new(&row.frontmatter, formulas);
        // Collect results first to avoid borrowing frontmatter
        // immutably (for the context) while mutably inserting.
        let results: Vec<(String, String)> = names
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

fn apply_sort(rows: &mut Vec<BaseQueryRow>, sort: &[SortSpec]) {
    if sort.is_empty() {
        return;
    }
    // Resolve every key once, not once per comparison.
    let mut keyed: Vec<(Vec<SortKey>, BaseQueryRow)> = std::mem::take(rows)
        .into_iter()
        .map(|row| {
            let keys = sort
                .iter()
                .map(|s| resolve_property_value(&s.property, &row.path, &row.frontmatter))
                .map(|value| SortKey::new(value.as_deref()))
                .collect();
            (keys, row)
        })
        .collect();
    let descending: Vec<bool> = sort
        .iter()
        .map(|s| s.direction.eq_ignore_ascii_case("DESC"))
        .collect();
    keyed.sort_by(|(a, _), (b, _)| {
        a.iter()
            .zip(b)
            .zip(&descending)
            .map(|((a, b), desc)| if *desc { b.compare(a) } else { a.compare(b) })
            .find(|ord| ord.is_ne())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    rows.extend(keyed.into_iter().map(|(_, row)| row));
}

#[cfg(test)]
mod tests;
