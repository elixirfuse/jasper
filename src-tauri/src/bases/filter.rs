//! Filter operator registry: parses a [`super::FilterNode::Leaf`]'s raw
//! expression string into a recognized operator + evaluates it against a
//! file's frontmatter map. This is deliberately NOT the full Bases formula
//! language (arithmetic, type methods, `and`/`or`/`not` array reduction,
//! etc. — see the deep-dive card's `NK` AST) — that's the formula AST
//! evaluator, a separate slice of this card. This registry recognizes a
//! small set of common leaf shapes:
//!
//!   - `property.isEmpty()` / `isEmpty(property)`
//!   - `property.contains("needle")`
//!   - `property.matches("pattern")` (via [`super::regex_lite`])
//!   - `property == "literal"` / `property != "literal"`
//!   - `property > "literal"` / `<` / `>=` / `<=` (generic comparison)
//!
//! `> < >= <=` are generic ordered comparisons whose numeric-vs-date-vs-string
//! semantics are decided at EVAL time, not parse time: if both the
//! frontmatter value and the literal parse as `f64` they compare numerically
//! (`rating > 3`); else if both look like ISO 8601 dates they compare
//! chronologically (`due > "2024-01-01"`); else they compare as plain
//! strings. This is why a non-date literal no longer errors at parse time —
//! that previously killed a whole view over a single numeric filter.
//!
//! `property` is resolved through [`super::resolve_property_value`] at eval
//! time, so a `file.`/`note.` prefix is honored there (not stripped at parse
//! time). An expression matching none of these shapes is a
//! [`super::BaseParseError::Filter`], never a silently-false match —
//! round-tripping arbitrary formula leaves is follow-on scope.

use std::collections::HashMap;

use super::{regex_lite, resolve_property_value, unquote, BaseParseError, FilterNode};

/// A single recognized filter operator + its operand(s). The comparison
/// operators (`Gt`/`Lt`/`Ge`/`Le`) store the raw literal; whether the compare
/// is numeric, chronological, or lexical is decided per file at eval time
/// (see [`eval_filter_expr`]).
#[derive(Debug, Clone, PartialEq)]
pub enum FilterOp {
    IsEmpty,
    Contains(String),
    /// Compiled regex pattern, parsed once at [`compile_filter_node`] time and
    /// reused per file — no process-lifetime pattern cache (see `regex_lite`).
    Matches(regex_lite::ParsedPattern),
    Eq(String),
    Ne(String),
    Gt(String),
    Lt(String),
    Ge(String),
    Le(String),
}

/// A parsed leaf filter: the frontmatter property it reads + the operator
/// to evaluate against its value.
#[derive(Debug, Clone, PartialEq)]
pub struct FilterExpr {
    pub property: String,
    pub op: FilterOp,
}

/// Preserve the property text verbatim (only trimming surrounding space). Any
/// `file.`/`note.` prefix is intentionally KEPT — resolution happens at eval
/// time in [`super::resolve_property_value`], so `file.name` reaches the
/// pseudo-field path instead of being flattened to a bare `name` lookup.
fn normalize_property(prop: &str) -> String {
    prop.trim().to_string()
}

/// `<prop>.<name>()` -> `Some(prop)`.
fn strip_dot_call<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    s.strip_suffix(&format!(".{name}()"))
}

/// `<name>(<inner>)` -> `Some(inner)`.
fn strip_fn_call<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    s.strip_prefix(&format!("{name}("))?.strip_suffix(')')
}

/// `<prop>.<name>(<arg>)` -> `Some((prop, arg))`.
fn strip_dot_call_arg<'a>(s: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let marker = format!(".{name}(");
    let idx = s.find(&marker)?;
    let arg = s.strip_suffix(')')?;
    Some((&s[..idx], &arg[idx + marker.len()..]))
}

/// Find the first top-level (not-inside-quotes) occurrence of `op` in `s`.
fn find_top_level(s: &str, op: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let opb = op.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = in_quote {
            if c == q {
                in_quote = None;
            }
        } else if c == b'"' || c == b'\'' {
            in_quote = Some(c);
        } else if i + opb.len() <= bytes.len() && &bytes[i..i + opb.len()] == opb {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Comparison operators tried longest-first so `>=`/`<=` aren't shadowed by
/// a `>`/`<` match on their first byte.
const COMPARISON_OPS: [&str; 6] = [">=", "<=", "==", "!=", ">", "<"];

fn comparison_op(op: &str, literal: String) -> FilterOp {
    match op {
        ">=" => FilterOp::Ge(literal),
        "<=" => FilterOp::Le(literal),
        "==" => FilterOp::Eq(literal),
        "!=" => FilterOp::Ne(literal),
        ">" => FilterOp::Gt(literal),
        "<" => FilterOp::Lt(literal),
        _ => unreachable!("comparison_op called with an op outside COMPARISON_OPS"),
    }
}

/// Validate `s` looks like an ISO 8601 date (`YYYY-MM-DD`, optionally with a
/// time suffix): enough structure that string comparison sorts correctly,
/// without pulling in a date-parsing crate.
fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

/// Parse a leaf filter's raw expression string into a [`FilterExpr`].
pub fn parse_filter_expr(raw: &str) -> Result<FilterExpr, BaseParseError> {
    let s = raw.trim();

    if let Some(prop) = strip_dot_call(s, "isEmpty") {
        return Ok(FilterExpr {
            property: normalize_property(prop),
            op: FilterOp::IsEmpty,
        });
    }
    if let Some(inner) = strip_fn_call(s, "isEmpty") {
        return Ok(FilterExpr {
            property: normalize_property(inner),
            op: FilterOp::IsEmpty,
        });
    }
    if let Some((prop, arg)) = strip_dot_call_arg(s, "contains") {
        return Ok(FilterExpr {
            property: normalize_property(prop),
            op: FilterOp::Contains(unquote(arg)),
        });
    }
    if let Some((prop, arg)) = strip_dot_call_arg(s, "matches") {
        let pattern = unquote(arg);
        // Compile once here (validates length + syntax); the parsed pattern is
        // stored in the leaf and reused per file, then dropped with the query.
        let compiled = regex_lite::compile(&pattern)?;
        return Ok(FilterExpr {
            property: normalize_property(prop),
            op: FilterOp::Matches(compiled),
        });
    }

    for op in COMPARISON_OPS {
        if let Some(idx) = find_top_level(s, op) {
            let prop = normalize_property(&s[..idx]);
            let literal = unquote(s[idx + op.len()..].trim());
            // No parse-time type check: numeric-vs-date-vs-string is decided
            // per file at eval time, so a numeric literal (`rating > 3`) is
            // valid instead of erroring the whole view.
            return Ok(FilterExpr {
                property: prop,
                op: comparison_op(op, literal),
            });
        }
    }

    Err(BaseParseError::Filter(format!(
        "unrecognized filter expression: '{s}'"
    )))
}

/// Evaluate one parsed [`FilterExpr`] against a file (its vault-relative
/// `path` + frontmatter map). The property is resolved through the shared
/// [`super::resolve_property_value`] accessor so `file.*` pseudo-fields work.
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
        FilterOp::Contains(needle) => value.map(|v| v.contains(needle.as_str())).unwrap_or(false),
        FilterOp::Matches(pattern) => match value {
            Some(v) => pattern.is_match(v)?,
            None => false,
        },
        FilterOp::Eq(lit) => value == Some(lit.as_str()),
        FilterOp::Ne(lit) => value != Some(lit.as_str()),
        FilterOp::Gt(lit) => compare(value, lit, |o| o == std::cmp::Ordering::Greater),
        FilterOp::Lt(lit) => compare(value, lit, |o| o == std::cmp::Ordering::Less),
        FilterOp::Ge(lit) => compare(value, lit, |o| o != std::cmp::Ordering::Less),
        FilterOp::Le(lit) => compare(value, lit, |o| o != std::cmp::Ordering::Greater),
    })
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

/// A [`FilterNode`] whose leaves have been parsed once into [`FilterExpr`]
/// (and whose `matches(...)` regexes have been validated once). `query_base`
/// compiles the combined filter tree ONCE up front, then evaluates the
/// compiled tree per file — instead of re-parsing/re-validating every leaf on
/// every file. A genuinely unparseable leaf errors at [`compile_filter_node`]
/// time (once, before the per-file loop), preserving the old "unparseable
/// leaf errors the query" behavior.
#[derive(Debug, Clone, PartialEq)]
pub enum CompiledFilter {
    Leaf(FilterExpr),
    And(Vec<CompiledFilter>),
    Or(Vec<CompiledFilter>),
    Not(Vec<CompiledFilter>),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn fm(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn parses_and_evaluates_is_empty() {
        let expr = parse_filter_expr("status.isEmpty()").unwrap();
        assert_eq!(expr.op, FilterOp::IsEmpty);
        assert!(eval_filter_expr(&expr, "", &fm(&[])).unwrap());
        assert!(eval_filter_expr(&expr, "", &fm(&[("status", "")])).unwrap());
        assert!(!eval_filter_expr(&expr, "", &fm(&[("status", "active")])).unwrap());
    }

    #[test]
    fn parses_and_evaluates_contains() {
        let expr = parse_filter_expr("tags.contains(\"project\")").unwrap();
        assert_eq!(expr.property, "tags");
        assert!(eval_filter_expr(&expr, "", &fm(&[("tags", "my-project-x")])).unwrap());
        assert!(!eval_filter_expr(&expr, "", &fm(&[("tags", "other")])).unwrap());
    }

    #[test]
    fn parses_and_evaluates_matches_regex() {
        // `file.name` now keeps its prefix through parse and resolves from the
        // file path at eval time (not a bare `name` frontmatter key).
        let expr = parse_filter_expr("file.name.matches(\"^proj-[0-9]+$\")").unwrap();
        assert_eq!(expr.property, "file.name");
        assert!(eval_filter_expr(&expr, "proj-42.md", &fm(&[])).unwrap());
        assert!(!eval_filter_expr(&expr, "proj-x.md", &fm(&[])).unwrap());
    }

    #[test]
    fn parses_and_evaluates_date_comparisons() {
        let after = parse_filter_expr("note.due > \"2024-01-01\"").unwrap();
        assert!(matches!(after.op, FilterOp::Gt(_)));
        assert!(eval_filter_expr(&after, "", &fm(&[("due", "2024-06-15")])).unwrap());
        assert!(!eval_filter_expr(&after, "", &fm(&[("due", "2023-12-31")])).unwrap());

        let before_or_eq = parse_filter_expr("due <= \"2024-01-01\"").unwrap();
        assert!(eval_filter_expr(&before_or_eq, "", &fm(&[("due", "2024-01-01")])).unwrap());
        assert!(!eval_filter_expr(&before_or_eq, "", &fm(&[("due", "2024-01-02")])).unwrap());
    }

    #[test]
    fn numeric_comparison_parses_and_evaluates() {
        // A numeric literal no longer errors at parse time; it compares
        // numerically (so `10 > 3`, not the lexical `"10" < "3"`).
        let gt = parse_filter_expr("rating > 3").unwrap();
        assert!(matches!(gt.op, FilterOp::Gt(_)));
        assert!(eval_filter_expr(&gt, "", &fm(&[("rating", "10")])).unwrap());
        assert!(!eval_filter_expr(&gt, "", &fm(&[("rating", "2")])).unwrap());
        // Missing property never satisfies a comparison.
        assert!(!eval_filter_expr(&gt, "", &fm(&[])).unwrap());
    }

    #[test]
    fn string_comparison_falls_back_to_lexical() {
        // Neither side is numeric or an ISO date -> plain string order.
        let gt = parse_filter_expr("status > \"alpha\"").unwrap();
        assert!(eval_filter_expr(&gt, "", &fm(&[("status", "beta")])).unwrap());
        assert!(!eval_filter_expr(&gt, "", &fm(&[("status", "aardvark")])).unwrap());
    }

    #[test]
    fn eq_and_ne_operators() {
        let eq = parse_filter_expr("status == \"active\"").unwrap();
        assert!(eval_filter_expr(&eq, "", &fm(&[("status", "active")])).unwrap());
        assert!(!eval_filter_expr(&eq, "", &fm(&[("status", "done")])).unwrap());

        let ne = parse_filter_expr("status != \"active\"").unwrap();
        assert!(eval_filter_expr(&ne, "", &fm(&[("status", "done")])).unwrap());
    }

    #[test]
    fn unrecognized_expression_is_a_filter_error() {
        // No recognized operator at all (not a comparison, isEmpty, contains,
        // or matches) -> a filter error, never a silently-false match.
        let err = parse_filter_expr("sum(values)").unwrap_err();
        assert!(matches!(err, BaseParseError::Filter(_)));
    }

    #[test]
    fn eval_filter_node_and_or_not_combinators() {
        let and = FilterNode::And(vec![
            FilterNode::Leaf("status == \"active\"".to_string()),
            FilterNode::Leaf("priority == \"P0\"".to_string()),
        ]);
        assert!(
            eval_filter_node(&and, "", &fm(&[("status", "active"), ("priority", "P0")])).unwrap()
        );
        assert!(
            !eval_filter_node(&and, "", &fm(&[("status", "active"), ("priority", "P1")])).unwrap()
        );

        let or = FilterNode::Or(vec![
            FilterNode::Leaf("priority == \"P0\"".to_string()),
            FilterNode::Leaf("priority == \"P1\"".to_string()),
        ]);
        assert!(eval_filter_node(&or, "", &fm(&[("priority", "P1")])).unwrap());
        assert!(!eval_filter_node(&or, "", &fm(&[("priority", "P2")])).unwrap());

        let not = FilterNode::Not(vec![FilterNode::Leaf("status == \"archived\"".to_string())]);
        assert!(eval_filter_node(&not, "", &fm(&[("status", "active")])).unwrap());
        assert!(!eval_filter_node(&not, "", &fm(&[("status", "archived")])).unwrap());
    }

    #[test]
    fn compiled_filter_evaluates_like_raw_node() {
        let node = FilterNode::And(vec![
            FilterNode::Leaf("status == \"active\"".to_string()),
            FilterNode::Leaf("file.name.matches(\"^proj-\")".to_string()),
        ]);
        let compiled = compile_filter_node(&node).unwrap();
        assert!(eval_compiled(&compiled, "proj-1.md", &fm(&[("status", "active")])).unwrap());
        assert!(!eval_compiled(&compiled, "other.md", &fm(&[("status", "active")])).unwrap());
    }

    #[test]
    fn compile_surfaces_unparseable_leaf_once() {
        let node = FilterNode::Or(vec![
            FilterNode::Leaf("status == \"active\"".to_string()),
            FilterNode::Leaf("sum(values)".to_string()),
        ]);
        assert!(matches!(
            compile_filter_node(&node),
            Err(BaseParseError::Filter(_))
        ));
    }
}
