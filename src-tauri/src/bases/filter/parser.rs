use super::types::{CompiledFilter, FilterExpr, FilterOp};
use crate::bases::{regex_lite, unquote, BaseParseError, MAX_NESTING_DEPTH};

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

/// Find the first occurrence of `op` in `s` that is not inside quotes.
fn find_unquoted(s: &str, op: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut found = None;
    scan_unquoted(s, |i| {
        if bytes[i..].starts_with(op.as_bytes()) {
            found = Some(i);
        }
        found.is_none()
    });
    found
}

/// Call `visit` with the offset of each byte of `s` outside quotes, until it
/// returns false.
fn scan_unquoted(s: &str, mut visit: impl FnMut(usize) -> bool) {
    let bytes = s.as_bytes();
    let mut in_quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(q) = in_quote {
            // A backslash escapes the next byte (`\"`, `\\`), so an escaped
            // quote inside a literal does not end the quoted region.
            if c == b'\\' && q == b'"' {
                i += 2;
                continue;
            }
            if c == q {
                in_quote = None;
            }
        } else if c == b'"' || c == b'\'' {
            in_quote = Some(c);
        } else if !visit(i) {
            return;
        }
        i += 1;
    }
}

/// Split `s` on every `op` that is outside quotes and parentheses.
fn split_top_level<'a>(s: &'a str, op: &str) -> Vec<&'a str> {
    let bytes = s.as_bytes();
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    scan_unquoted(s, |i| {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            _ if depth == 0 && i >= start && bytes[i..].starts_with(op.as_bytes()) => {
                parts.push(&s[start..i]);
                start = i + op.len();
            }
            _ => {}
        }
        true
    });
    parts.push(&s[start..]);
    parts
}

/// `(<inner>)` -> `Some(inner)` when the first `(` closes at the very end.
fn strip_wrapping_parens(s: &str) -> Option<&str> {
    let inner = s.strip_prefix('(')?.strip_suffix(')')?;
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut close = None;
    scan_unquoted(s, |i| {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            close = Some(i);
        }
        close.is_none()
    });
    (close == Some(s.len() - 1)).then_some(inner)
}

/// Strip surrounding quotes from a filter literal and, for double-quoted
/// literals, resolve the `\"` and `\\` escapes. Single-quoted and bare
/// literals are verbatim (YAML-style), matching `scan_unquoted`.
fn unquote_literal(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('"') && t.ends_with('"') {
        let inner = &t[1..t.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some(n @ ('"' | '\\')) => out.push(n),
                    Some(n) => {
                        out.push('\\');
                        out.push(n);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    unquote(t)
}

/// Comparison operators, longest first so that `>=`/`<=` win over the `>`/`<`
/// at the same position.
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
pub(crate) fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if !(b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    // Calendar check: reject `2026-02-31`, month 13, day 00.
    let year: u32 = s[0..4].parse().unwrap_or(0);
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    let leap = (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

/// Parse one filter line: `||`, then `&&`, then a leading `!` or a pair of
/// parentheses, then a single test ([`parse_filter_expr`]). Chains become one
/// flat `Or`/`And`, so a long one adds no nesting.
pub(super) fn parse_filter_tree(raw: &str) -> Result<CompiledFilter, BaseParseError> {
    parse_filter_tree_depth(raw, 0)
}

fn parse_filter_tree_depth(raw: &str, depth: usize) -> Result<CompiledFilter, BaseParseError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(BaseParseError::Filter(
            "maximum nesting depth exceeded".to_string(),
        ));
    }
    let s = raw.trim();
    let children = |parts: Vec<&str>| {
        parts
            .into_iter()
            .map(|p| parse_filter_tree_depth(p, depth + 1))
            .collect::<Result<Vec<_>, _>>()
    };
    let any = split_top_level(s, "||");
    if any.len() > 1 {
        return Ok(CompiledFilter::Or(children(any)?));
    }
    let all = split_top_level(s, "&&");
    if all.len() > 1 {
        return Ok(CompiledFilter::And(children(all)?));
    }
    if let Some(rest) = s.strip_prefix('!').filter(|r| !r.starts_with('=')) {
        // `Not` over one child is plain negation.
        return Ok(CompiledFilter::Not(children(vec![rest])?));
    }
    if let Some(inner) = strip_wrapping_parens(s) {
        return parse_filter_tree_depth(inner, depth + 1);
    }
    parse_filter_expr(s).map(CompiledFilter::Leaf)
}

/// Parse a single test (no `&&`, `||` or leading `!`) into a [`FilterExpr`].
pub fn parse_filter_expr(raw: &str) -> Result<FilterExpr, BaseParseError> {
    let expr = parse_test(raw.trim())?;
    // Formulas are only computed for the rows a filter lets through, so this
    // would always see a missing value.
    if expr.property.starts_with("formula.") {
        return Err(BaseParseError::Filter(format!(
            "filtering on a formula is not supported: '{}'",
            expr.property
        )));
    }
    Ok(expr)
}

fn parse_test(s: &str) -> Result<FilterExpr, BaseParseError> {
    if find_unquoted(s, "&&").is_some() || find_unquoted(s, "||").is_some() {
        return Err(BaseParseError::Filter(format!(
            "unbalanced parentheses in filter expression: '{s}'"
        )));
    }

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
            op: FilterOp::Contains(unquote_literal(arg)),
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

    // The operator is the first one in the text: in `range == a>=b` the `>=`
    // belongs to the literal. `min_by_key` keeps the earlier entry on a tie.
    let first = COMPARISON_OPS
        .iter()
        .filter_map(|op| find_unquoted(s, op).map(|idx| (idx, *op)))
        .min_by_key(|(idx, _)| *idx);
    if let Some((idx, op)) = first {
        // No parse-time type check: numeric-vs-date-vs-string is decided
        // per file at eval time, so a numeric literal (`rating > 3`) is
        // valid instead of erroring the whole view.
        return Ok(FilterExpr {
            property: normalize_property(&s[..idx]),
            op: comparison_op(op, unquote_literal(&s[idx + op.len()..])),
        });
    }

    Err(BaseParseError::Filter(format!(
        "unrecognized filter expression: '{s}'"
    )))
}
