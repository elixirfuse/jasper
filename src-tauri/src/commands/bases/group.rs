//! Group + per-group summary computation for `query_base` (split out of
//! `commands/bases.rs` to keep it under the repo's ~400-line guideline).

use std::collections::HashMap;

use super::{BaseQueryGroup, BaseQueryRow};
use crate::bases::{resolve_property_value, GroupBy, SortKey};

// ── Group & Summarise ───────────────────────────────────────

pub(super) fn group_and_summarise(
    rows: &[BaseQueryRow],
    gb: &GroupBy,
    summary_exprs: &HashMap<String, String>,
    formulas: &HashMap<String, String>,
    view_order: &[String],
    group_order: &[String],
) -> Vec<BaseQueryGroup> {
    let mut groups: Vec<BaseQueryGroup> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new(); // key -> index
    for row in rows {
        // A formula always yields a value; one that failed or had nothing to
        // work on yields "", which is no value to group by.
        let value = resolve_property_value(&gb.property, &row.path, &row.frontmatter)
            .filter(|v| !(v.is_empty() && gb.property.trim().starts_with("formula.")));
        let missing = value.is_none();
        let key = value.unwrap_or_else(|| "(none)".to_string());
        // Case-insensitive grouping is the Obsidian default.
        // The missing bucket gets a key no real value can lowercase to, so a
        // note whose value is literally "(none)" never merges into it.
        let key_lower = if missing {
            "\0missing".to_string()
        } else {
            key.to_lowercase()
        };
        if let Some(&idx) = seen.get(&key_lower) {
            groups[idx].rows.push(row.clone());
        } else {
            seen.insert(key_lower, groups.len());
            groups.push(BaseQueryGroup {
                key: key.clone(),
                rows: vec![row.clone()],
                summaries: HashMap::new(),
                missing,
            });
        }
    }
    // Sort groups by key (ASC by default, per Obsidian).
    let desc = gb.direction.to_uppercase() == "DESC";
    let sort_key = |g: &BaseQueryGroup| SortKey::new((!g.missing).then_some(g.key.as_str()));
    groups.sort_by(|a, b| {
        let ord = sort_key(a).compare(&sort_key(b));
        if desc {
            ord.reverse()
        } else {
            ord
        }
    });
    // `groupOrder` pins listed groups first, in the listed order (stable, so
    // the remaining groups keep their key order).
    if !group_order.is_empty() {
        let rank = |k: &str| {
            group_order
                .iter()
                .position(|g| g.eq_ignore_ascii_case(k))
                .unwrap_or(usize::MAX)
        };
        groups.sort_by_key(|g| rank(&g.key));
    }
    // Compute summaries per group.
    for group in &mut groups {
        compute_summaries(group, summary_exprs, formulas, view_order);
    }
    groups
}

fn compute_summaries(
    group: &mut BaseQueryGroup,
    summary_exprs: &HashMap<String, String>,
    formulas: &HashMap<String, String>,
    _view_order: &[String],
) {
    if summary_exprs.is_empty() || group.rows.is_empty() {
        return;
    }
    for (col, expr_text) in summary_exprs {
        let val = eval_summary_expr(expr_text, &group.rows, formulas);
        group.summaries.insert(col.clone(), val);
    }
}

/// Split `fnName(prop)` into its two trimmed parts.
pub(super) fn summary_call(expr: &str) -> Option<(&str, &str)> {
    let (name, prop) = expr.trim().strip_suffix(')')?.split_once('(')?;
    Some((name.trim(), prop.trim()))
}

/// Evaluate a summary expression against a group's rows. Supported forms:
/// `count()` (number of rows), `sum(col)` (numeric sum of a property),
/// `avg(col)` (average), `min(col)` / `max(col)` (extremes). Unsupported
/// expressions return the raw expression text so the frontend can show a
/// diagnostic.
fn eval_summary_expr(
    expr: &str,
    rows: &[BaseQueryRow],
    _formulas: &HashMap<String, String>,
) -> String {
    let expr = expr.trim();
    if expr.eq_ignore_ascii_case("count()") {
        return rows.len().to_string();
    }
    if let Some((fn_name, col)) = summary_call(expr) {
        let mut nums: Vec<f64> = Vec::new();
        for row in rows {
            let val = resolve_property_value(col, &row.path, &row.frontmatter).unwrap_or_default();
            if let Ok(n) = val.parse::<f64>() {
                nums.push(n);
            }
        }
        if nums.is_empty() {
            return "0".to_string();
        }
        match fn_name.to_lowercase().as_str() {
            "sum" => return nums.iter().sum::<f64>().to_string(),
            "avg" => {
                let avg = nums.iter().sum::<f64>() / nums.len() as f64;
                return format!("{:.2}", avg);
            }
            "min" => {
                let min = nums.iter().fold(f64::INFINITY, |a, &b| a.min(b));
                return min.to_string();
            }
            "max" => {
                let max = nums.iter().fold(f64::NEG_INFINITY, |a, &b| a.max(b));
                return max.to_string();
            }
            _ => {}
        }
    }
    // Fallback: return the raw expression for diagnostics.
    expr.to_string()
}
