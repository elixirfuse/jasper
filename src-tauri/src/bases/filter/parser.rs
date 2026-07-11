use super::types::{FilterExpr, FilterOp};
use crate::bases::{regex_lite, unquote, BaseParseError};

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
pub(crate) fn is_iso_date(s: &str) -> bool {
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
