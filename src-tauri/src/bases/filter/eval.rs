use super::parser::{is_iso_date, parse_filter_expr};
use super::types::{CompiledFilter, FilterExpr, FilterOp};
use crate::bases::{resolve_property_value, BaseParseError, FilterNode};
use crate::unicode_fold::fold_marks;
use std::collections::HashMap;

/// Evaluate one parsed [`FilterExpr`] against a file (its vault-relative
/// `path` + frontmatter map). The property is resolved through the shared
/// [`resolve_property_value`] accessor so `file.*` pseudo-fields work.
/// A missing property is treated as empty/absent (matches `isEmpty` but no
/// other operator) rather than an error — most notes won't carry every
/// property a `.base` filter references.
pub fn eval_filter_expr(
    expr: &FilterExpr,
    path: &str,
    frontmatter: &HashMap<String, String>,
) -> Result<bool, BaseParseError> {
    let resolved = resolve_property_value(&expr.property, path, frontmatter);
    let value = resolved.as_deref();
    Ok(match &expr.op {
        FilterOp::IsEmpty => value.map(|v| v.trim().is_empty()).unwrap_or(true),
        // Text operators are accent-insensitive (`cafe` matches `Café`) but
        // stay case-sensitive; `fold_marks` is the identity on ASCII, so
        // numbers/dates/booleans keep exact semantics.
        FilterOp::Contains(needle) => value
            .map(|v| fold_marks(v).contains(fold_marks(needle).as_str()))
            .unwrap_or(false),
        FilterOp::Matches(pattern) => match value {
            Some(v) => pattern.is_match(v)?,
            None => false,
        },
        FilterOp::Eq(lit) => value.is_some_and(|v| text_eq(v, lit)),
        FilterOp::Ne(lit) => !value.is_some_and(|v| text_eq(v, lit)),
        FilterOp::Gt(lit) => compare(value, lit, |o| o == std::cmp::Ordering::Greater),
        FilterOp::Lt(lit) => compare(value, lit, |o| o == std::cmp::Ordering::Less),
        FilterOp::Ge(lit) => compare(value, lit, |o| o != std::cmp::Ordering::Less),
        FilterOp::Le(lit) => compare(value, lit, |o| o != std::cmp::Ordering::Greater),
    })
}

/// Accent-insensitive, case-sensitive equality. Exact (byte) equality is
/// checked first so the common path allocates nothing.
fn text_eq(a: &str, b: &str) -> bool {
    a == b || (!(a.is_ascii() && b.is_ascii()) && fold_marks(a) == fold_marks(b))
}

/// Ordered comparison of `value` against `lit`, deciding the ordering domain
/// at eval time: numeric if both parse as `f64`, else chronological if both
/// look like ISO dates, else plain lexical string order. A missing property
/// never satisfies a comparison.
fn compare(value: Option<&str>, lit: &str, want: impl Fn(std::cmp::Ordering) -> bool) -> bool {
    let Some(v) = value else {
        return false;
    };
    let v = v.trim();
    let lit = lit.trim();
    if let (Ok(a), Ok(b)) = (v.parse::<f64>(), lit.parse::<f64>()) {
        if let Some(ord) = a.partial_cmp(&b) {
            return want(ord);
        }
    }
    if is_iso_date(v) && is_iso_date(lit) {
        return want(v.cmp(lit));
    }
    want(v.cmp(lit))
}

/// Parse every leaf of `node` once, returning an eval-ready [`CompiledFilter`].
pub fn compile_filter_node(node: &FilterNode) -> Result<CompiledFilter, BaseParseError> {
    Ok(match node {
        FilterNode::Leaf(raw) => CompiledFilter::Leaf(parse_filter_expr(raw)?),
        FilterNode::And(children) => CompiledFilter::And(compile_children(children)?),
        FilterNode::Or(children) => CompiledFilter::Or(compile_children(children)?),
        FilterNode::Not(children) => CompiledFilter::Not(compile_children(children)?),
    })
}

fn compile_children(children: &[FilterNode]) -> Result<Vec<CompiledFilter>, BaseParseError> {
    children.iter().map(compile_filter_node).collect()
}

/// Evaluate a pre-compiled filter tree against one file (its vault-relative
/// `path` + frontmatter), matching Obsidian's `hY`/`dY`/`fY`/`mY` semantics
/// (deep-dive card): `and` = every child true, `or` = some child true,
/// `not` = NOT every child true (i.e. at least one child false).
pub fn eval_compiled(
    node: &CompiledFilter,
    path: &str,
    frontmatter: &HashMap<String, String>,
) -> Result<bool, BaseParseError> {
    match node {
        CompiledFilter::Leaf(expr) => eval_filter_expr(expr, path, frontmatter),
        CompiledFilter::And(children) => {
            for c in children {
                if !eval_compiled(c, path, frontmatter)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        CompiledFilter::Or(children) => {
            for c in children {
                if eval_compiled(c, path, frontmatter)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        CompiledFilter::Not(children) => {
            for c in children {
                if !eval_compiled(c, path, frontmatter)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    }
}

/// Recursively evaluate a raw [`FilterNode`] against a file, compiling it on
/// the fly. Prefer [`compile_filter_node`] + [`eval_compiled`] when evaluating
/// many files (compile once, eval per file); this convenience wrapper is for
/// one-off evaluation and tests.
pub fn eval_filter_node(
    node: &FilterNode,
    path: &str,
    frontmatter: &HashMap<String, String>,
) -> Result<bool, BaseParseError> {
    eval_compiled(&compile_filter_node(node)?, path, frontmatter)
}
