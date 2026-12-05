use super::eval::{compile_filter_node, eval_compiled, eval_filter_expr, eval_filter_node};
use super::parser::parse_filter_expr;
use super::types::FilterOp;
use crate::bases::BaseParseError;
use crate::bases::FilterNode;
use std::collections::HashMap;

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
    assert!(eval_filter_node(&and, "", &fm(&[("status", "active"), ("priority", "P0")])).unwrap());
    assert!(!eval_filter_node(&and, "", &fm(&[("status", "active"), ("priority", "P1")])).unwrap());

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

#[test]
fn iso_date_rejects_impossible_dates() {
    use super::parser::is_iso_date;
    assert!(is_iso_date("2024-02-29"));
    assert!(!is_iso_date("2026-02-31"));
    assert!(!is_iso_date("2026-13-01"));
    assert!(!is_iso_date("2026-00-10"));
}

#[test]
fn filter_literal_handles_escaped_quotes_and_backslashes() {
    use super::parser::parse_filter_expr;
    let e = parse_filter_expr(r#"title == "say \"hi\" == ok""#).unwrap();
    assert!(matches!(e.op, FilterOp::Eq(ref v) if v == r#"say "hi" == ok"#));
    let e = parse_filter_expr(r#"path == "a\\b""#).unwrap();
    assert!(matches!(e.op, FilterOp::Eq(ref v) if v == r"a\b"));
}

#[test]
fn text_operators_are_accent_insensitive_but_case_sensitive() {
    let contains = parse_filter_expr("city.contains(\"lodz\")").unwrap();
    assert!(eval_filter_expr(&contains, "", &fm(&[("city", "Łódź lodz")])).unwrap());
    assert!(eval_filter_expr(&contains, "", &fm(&[("city", "near łódź")])).unwrap());
    // Case is still significant: `lodz` does not match `Łódź` alone.
    assert!(!eval_filter_expr(&contains, "", &fm(&[("city", "Łódź")])).unwrap());

    let eq = parse_filter_expr("place == \"Cafe\"").unwrap();
    assert!(eval_filter_expr(&eq, "", &fm(&[("place", "Café")])).unwrap());
    assert!(!eval_filter_expr(&eq, "", &fm(&[("place", "café")])).unwrap());
    let ne = parse_filter_expr("street != \"Strasse\"").unwrap();
    assert!(!eval_filter_expr(&ne, "", &fm(&[("street", "Straße")])).unwrap());
    assert!(eval_filter_expr(&ne, "", &fm(&[])).unwrap());

    // Non-text equality is unchanged: exact string of the literal.
    let num = parse_filter_expr("rating == 5").unwrap();
    assert!(eval_filter_expr(&num, "", &fm(&[("rating", "5")])).unwrap());
    assert!(!eval_filter_expr(&num, "", &fm(&[("rating", "5.0")])).unwrap());

    // file.name pseudo-field folds too.
    let name = parse_filter_expr("file.name.contains(\"Resume\")").unwrap();
    assert!(eval_filter_expr(&name, "jobs/Résumé.md", &fm(&[])).unwrap());
}
