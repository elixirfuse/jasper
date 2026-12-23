use std::collections::HashMap;

use crate::bases::BaseParseError;

use super::{eval_formula, FormulaContext, Value};

fn empty_ctx() -> (HashMap<String, String>, HashMap<String, String>) {
    (HashMap::new(), HashMap::new())
}

#[test]
fn arithmetic_precedence_and_grouping() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(eval_formula("1 + 2 * 3", &ctx).unwrap(), Value::Number(7.0));
    assert_eq!(
        eval_formula("(1 + 2) * 3", &ctx).unwrap(),
        Value::Number(9.0)
    );
    assert_eq!(eval_formula("10 % 3", &ctx).unwrap(), Value::Number(1.0));
}

#[test]
fn logical_and_comparison_operators() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        eval_formula("1 < 2 && 2 < 3", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        eval_formula("1 > 2 || 3 > 2", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(eval_formula("!(1 == 2)", &ctx).unwrap(), Value::Bool(true));
}

#[test]
fn typed_add_is_string_concat_when_not_both_numbers() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        eval_formula("\"count: \" + 3", &ctx).unwrap(),
        Value::Str("count: 3".to_string())
    );
    assert_eq!(eval_formula("1 + 2", &ctx).unwrap(), Value::Number(3.0));
}

#[test]
fn frontmatter_identifier_resolution() {
    let mut fm = HashMap::new();
    fm.insert("status".to_string(), "active".to_string());
    let formulas = HashMap::new();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        eval_formula("status", &ctx).unwrap(),
        Value::Str("active".to_string())
    );
    assert_eq!(
        eval_formula("note.status == \"active\"", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(eval_formula("missing", &ctx).unwrap(), Value::Null);
}

#[test]
fn method_calls_on_typed_values() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    // Formula `contains` is case-SENSITIVE (consistent with the filter-leaf
    // `Contains` operator in filter.rs), so "World" matches but "world" does
    // not. (Previously this lowercased both sides.)
    assert_eq!(
        eval_formula("\"Hello World\".contains(\"World\")", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        eval_formula("\"Hello World\".contains(\"world\")", &ctx).unwrap(),
        Value::Bool(false)
    );
    assert_eq!(
        eval_formula("\"\".isEmpty()", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        eval_formula("12.3456.round(2)", &ctx).unwrap(),
        Value::Number(12.35)
    );
    assert_eq!(
        eval_formula("2.5.toFixed(1)", &ctx).unwrap(),
        Value::Str("2.5".to_string())
    );
}

#[test]
fn global_functions_if_min_max() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        eval_formula("if(1 < 2, \"yes\", \"no\")", &ctx).unwrap(),
        Value::Str("yes".to_string())
    );
    assert_eq!(
        eval_formula("min(3, 1, 2)", &ctx).unwrap(),
        Value::Number(1.0)
    );
    assert_eq!(
        eval_formula("max(3, 1, 2)", &ctx).unwrap(),
        Value::Number(3.0)
    );
}

#[test]
fn list_literal_index_and_contains() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        eval_formula("[1, 2, 3][1]", &ctx).unwrap(),
        Value::Number(2.0)
    );
    assert_eq!(
        eval_formula("[1, 2, 3].contains(2)", &ctx).unwrap(),
        Value::Bool(true)
    );
    assert_eq!(
        eval_formula("list(1, 2).isEmpty()", &ctx).unwrap(),
        Value::Bool(false)
    );
}

#[test]
fn unsupported_method_and_global_are_formula_errors() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert!(matches!(
        eval_formula("3.bogusMethod()", &ctx).unwrap_err(),
        BaseParseError::Formula(_)
    ));
    assert!(matches!(
        eval_formula("now()", &ctx).unwrap_err(),
        BaseParseError::Formula(_)
    ));
}

#[test]
fn division_and_modulo_by_zero_are_errors() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert!(matches!(
        eval_formula("1 / 0", &ctx).unwrap_err(),
        BaseParseError::Formula(_)
    ));
    assert!(matches!(
        eval_formula("1 % 0", &ctx).unwrap_err(),
        BaseParseError::Formula(_)
    ));
}

#[test]
fn formula_memoizes_and_resolves_a_non_cyclic_chain() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    formulas.insert("double".to_string(), "2 * 3".to_string());
    formulas.insert("plus_one".to_string(), "formula.double + 1".to_string());
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(
        ctx.get_formula_value("plus_one").unwrap(),
        Value::Number(7.0)
    );
    // Second call hits the memoized `Done` slot, not a re-parse.
    assert_eq!(
        ctx.get_formula_value("plus_one").unwrap(),
        Value::Number(7.0)
    );
}

/// The acceptance-criterion case: a formula that (transitively) depends on
/// itself must return an error, not recurse forever.
#[test]
fn formula_cycle_detection_returns_error_not_infinite_loop() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    formulas.insert("a".to_string(), "formula.b".to_string());
    formulas.insert("b".to_string(), "formula.a".to_string());
    let ctx = FormulaContext::new(&fm, &formulas);
    let err = ctx.get_formula_value("a").unwrap_err();
    assert!(matches!(err, BaseParseError::Formula(_)));
}

#[test]
fn formula_self_reference_is_also_a_cycle() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    formulas.insert("a".to_string(), "formula.a".to_string());
    let ctx = FormulaContext::new(&fm, &formulas);
    let err = ctx.get_formula_value("a").unwrap_err();
    assert!(matches!(err, BaseParseError::Formula(_)));
}

#[test]
fn undefined_formula_name_resolves_to_null() {
    let fm = HashMap::new();
    let formulas = HashMap::new();
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(ctx.get_formula_value("nonexistent").unwrap(), Value::Null);
}

#[test]
fn deeply_nested_parens_parse_errors_not_panics() {
    // ~1000 nested `(x)` — without a depth cap this stack-overflows
    // (uncatchable abort); with the cap it returns a BaseParseError.
    let mut text = String::new();
    for _ in 0..1000 {
        text.push('(');
    }
    text.push('1');
    for _ in 0..1000 {
        text.push(')');
    }
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn deeply_nested_unary_parse_errors_not_panics() {
    // ~1000 `!!!...!1` — unary chain recursion.
    let mut text = String::new();
    for _ in 0..1000 {
        text.push('!');
    }
    text.push('1');
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn deeply_nested_method_call_args_parse_errors_not_panics() {
    // ~1000 nested `a.b(a.b(a.b(1)))` — the method-call argument path
    // (`parse_postfix` -> `parse_args` -> `parse_expr`) recurses too, and
    // must go through the same depth cap as parens/unary/lists.
    let mut text = String::new();
    for _ in 0..1000 {
        text.push_str("a.b(");
    }
    text.push('1');
    for _ in 0..1000 {
        text.push(')');
    }
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn deeply_nested_index_parse_errors_not_panics() {
    // ~1000 nested `a[a[a[1]]]` — the index-bracket path in `parse_postfix`.
    let mut text = String::new();
    for _ in 0..1000 {
        text.push_str("a[");
    }
    text.push('1');
    for _ in 0..1000 {
        text.push(']');
    }
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn oversized_flat_chain_is_rejected_without_overflowing() {
    // A flat `1+1+1+…` chain needs no nesting, so the depth cap never fires.
    // Parsed without the token cap, the left-nested tree it builds overflows
    // the stack when DROPPED (measured: 20,000 terms abort the process).
    let mut text = String::new();
    for _ in 0..200_000 {
        text.push_str("1+");
    }
    text.push('1');
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected token-cap error, got {err:?}"
    );
}

#[test]
fn token_cap_admits_a_formula_exactly_at_the_limit() {
    // 2048 numbers + 2047 `+` = 4095 tokens: the largest chain the cap admits.
    let mut at_cap = String::new();
    for _ in 0..2047 {
        at_cap.push_str("1+");
    }
    at_cap.push('1');
    assert!(
        super::parse::parse_formula(&at_cap).is_ok(),
        "a 4095-token formula must still parse"
    );
    // One more term (two more tokens) tips it over.
    at_cap.push_str("+1");
    let err = super::parse::parse_formula(&at_cap).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected token-cap error, got {err:?}"
    );
}

#[test]
fn deeply_nested_list_parse_errors_not_panics() {
    // ~1000 nested `[...[...]]`.
    let mut text = String::new();
    for _ in 0..1000 {
        text.push('[');
    }
    text.push('1');
    for _ in 0..1000 {
        text.push(']');
    }
    let err = super::parse::parse_formula(&text).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn tofixed_clamped_to_max_precision() {
    // toFixed(99999) should NOT allocate ~1 GB — it clamps to 100.
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    let result = eval_formula("3.1415.toFixed(99999)", &ctx).unwrap();
    // Should succeed (not error), and the output string should not be
    // absurdly long.
    if let Value::Str(s) = result {
        // 100 decimal digits max + "3." = 103 chars.
        assert!(
            s.len() <= 105,
            "toFixed(99999) produced {} chars, expected ≤105",
            s.len()
        );
    } else {
        panic!("expected string result from toFixed");
    }
}

#[test]
fn tofixed_negative_precision_is_an_error() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    let err = eval_formula("3.14.toFixed(-1)", &ctx).unwrap_err();
    assert!(matches!(err, BaseParseError::Formula(_)));
}

#[test]
fn deeply_nested_binary_eval_errors_not_panics() {
    // Build a deeply right-nested expression like `0+1+2+...+1000` which
    // produces a deeply nested AST (`Binary(Add, 0, Binary(Add, 1, ...))`).
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    // 1000 additions is a right-deep tree with 1000 Binary nodes.
    let text: String = (0..1000)
        .map(|_| "0+")
        .chain(std::iter::once("0"))
        .collect();
    let err = eval_formula(&text, &ctx).unwrap_err();
    assert!(
        matches!(err, BaseParseError::Formula(_)),
        "expected depth-cap error, got {err:?}"
    );
}

#[test]
fn moderately_nested_binary_still_works() {
    // 100 levels of nesting should be fine (under the 128 cap).
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    let text: String = (0..100).map(|_| "0+").chain(std::iter::once("0")).collect();
    let result = eval_formula(&text, &ctx).unwrap();
    assert_eq!(result, Value::Number(0.0));
}

#[test]
fn round_clamps_digit_count_to_avoid_overflow_to_nan() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    // round(1000) would overflow `powi` to inf -> NaN without the digit cap;
    // it should clamp and return a finite number.
    let result = eval_formula("1.5.round(1000)", &ctx).unwrap();
    assert_eq!(result, Value::Number(1.5));
    // round() with no args rounds to the nearest integer.
    assert_eq!(
        eval_formula("1.5.round()", &ctx).unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn list_index_with_non_finite_index_is_null_not_first_element() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    // `number("nan")` parses the string "nan" to f64::NAN (Rust's f64 FromStr
    // accepts it). Indexing a list with NaN must return Null, NOT items[0]
    // (the bug: `NaN as i64` saturates to 0).
    let result = eval_formula("[9, 8, 7][number(\"nan\")]", &ctx).unwrap();
    assert_eq!(result, Value::Null);
    // A finite out-of-range index is also Null.
    let result = eval_formula("[9, 8, 7][99]", &ctx).unwrap();
    assert_eq!(result, Value::Null);
}

#[test]
fn string_literal_honors_backslash_escapes() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    // `\"` does NOT terminate the string; the runtime value is `a"b`
    // (backslash-quote unescapes to a quote). It is NOT `a` (the prefix the
    // old lexer would have left as the whole string on early termination).
    let result = eval_formula("\"a\\\"b\"", &ctx).unwrap();
    assert_eq!(result, Value::Str("a\"b".to_string()));
    // `\\` unescapes to a single backslash.
    let result = eval_formula("\"a\\\\b\"", &ctx).unwrap();
    assert_eq!(result, Value::Str("a\\b".to_string()));
}

#[test]
fn string_methods_and_equality_are_accent_insensitive() {
    let (fm, formulas) = empty_ctx();
    let ctx = FormulaContext::new(&fm, &formulas);
    let t = |e: &str| eval_formula(e, &ctx).unwrap();
    assert_eq!(t("\"Visit Łódź\".contains(\"Lodz\")"), Value::Bool(true));
    assert_eq!(t("\"Straße\".endsWith(\"sse\")"), Value::Bool(true));
    assert_eq!(t("\"Élan\".startsWith(\"El\")"), Value::Bool(true));
    assert_eq!(t("\"Café\" == \"Cafe\""), Value::Bool(true));
    // Case stays significant; numbers stay exact.
    assert_eq!(t("\"Café\" == \"cafe\""), Value::Bool(false));
    assert_eq!(t("1 == 2"), Value::Bool(false));
}

/// Each `formula.x` lookup used to restart the depth counter at 0, so a long
/// acyclic chain recursed without bound and overflowed the stack (a process
/// abort). Run on a thread with tokio's 2 MiB blocking-thread stack, where
/// `query_base` evaluates formulas.
#[test]
fn a_long_formula_chain_is_an_error_not_a_stack_overflow() {
    let result = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let fm = HashMap::new();
            let mut formulas = HashMap::new();
            for i in 0..20_000 {
                formulas.insert(format!("f{i}"), format!("formula.f{}", i + 1));
            }
            formulas.insert("f20000".to_string(), "1".to_string());
            let ctx = FormulaContext::new(&fm, &formulas);
            ctx.get_formula_value("f0")
        })
        .unwrap()
        .join()
        .unwrap();
    assert!(matches!(result, Err(BaseParseError::Formula(_))));
}

#[test]
fn a_short_formula_chain_still_resolves() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    for i in 0..20 {
        formulas.insert(format!("f{i}"), format!("formula.f{} + 1", i + 1));
    }
    formulas.insert("f20".to_string(), "0".to_string());
    let ctx = FormulaContext::new(&fm, &formulas);
    assert_eq!(ctx.get_formula_value("f0").unwrap(), Value::Number(20.0));
}

/// Memoized `formula.f + formula.f` doubles a value per level. Without a size
/// cap, 40 levels ask for terabytes and abort the process.
#[test]
fn doubling_strings_hit_the_value_size_cap() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    formulas.insert("f0".to_string(), format!("\"{}\"", "a".repeat(32)));
    for i in 1..=20 {
        formulas.insert(
            format!("f{i}"),
            format!("formula.f{0} + formula.f{0}", i - 1),
        );
    }
    let ctx = FormulaContext::new(&fm, &formulas);
    assert!(matches!(
        ctx.get_formula_value("f20"),
        Err(BaseParseError::Formula(_))
    ));
}

#[test]
fn doubling_lists_hit_the_value_size_cap() {
    let fm = HashMap::new();
    let mut formulas = HashMap::new();
    formulas.insert("f0".to_string(), "\"x\"".to_string());
    for i in 1..=21 {
        formulas.insert(
            format!("f{i}"),
            format!("list(formula.f{0}, formula.f{0})", i - 1),
        );
    }
    let ctx = FormulaContext::new(&fm, &formulas);
    assert!(matches!(
        ctx.get_formula_value("f21"),
        Err(BaseParseError::Formula(_))
    ));
}

#[test]
fn frontmatter_numbers_and_booleans_are_typed() {
    let long_id = "12345678901234567890";
    let fm: HashMap<String, String> = [
        ("rating", "10"),
        ("price", "5"),
        ("tax", "3"),
        ("cost", "10.50"),
        ("delta", "-2"),
        ("zero", "0"),
        ("done", "false"),
        ("month", "007"),
        ("id", long_id),
        ("exp", "1e5"),
        ("inf", "inf"),
        ("phone", "+15551234567"),
        ("version", "1.10"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let formulas = HashMap::new();
    let ctx = FormulaContext::new(&fm, &formulas);
    let show = |text: &str| {
        eval_formula(text, &ctx)
            .unwrap_or_else(|e| panic!("{text}: {e}"))
            .display_string()
    };
    for (text, want) in [
        ("rating > 5", "true"),
        ("cost > 9", "true"),
        ("price + tax", "8"),
        ("price + 1", "6"),
        ("price + delta", "3"),
        ("if(done, \"yes\", \"no\")", "no"),
        ("if(zero, \"yes\", \"no\")", "no"),
        ("price.toFixed(2)", "5.00"),
        ("price.round()", "5"),
        // Text methods keep working on values that are now numbers/booleans.
        ("rating.isEmpty()", "false"),
        ("done.isEmpty()", "false"),
        ("rating.contains(\"1\")", "true"),
        ("rating.startsWith(\"1\")", "true"),
        ("rating.endsWith(\"1\")", "false"),
        ("done.upper()", "FALSE"),
        // Comparing with a quoted number still works, whatever its spelling.
        ("rating == \"10\"", "true"),
        ("version == \"1.10\"", "true"),
        ("done == \"false\"", "true"),
        ("list(\"9\", \"10\").contains(rating)", "true"),
        ("list(9, 10).contains(rating)", "true"),
        // Digits that are not a quantity stay the text they were.
        ("month", "007"),
        ("id", long_id),
        ("exp", "1e5"),
        ("inf", "inf"),
        ("phone", "+15551234567"),
    ] {
        assert_eq!(show(text), want, "{text}");
    }
}
