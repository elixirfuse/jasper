//! Airtable formula to vault Bases formula conversion (port of
//! `formula-converter.ts`).
//!
//! A converted formula is written into a `.base` file and only evaluated
//! when the user opens it, so a wrong function name would fail silently at
//! import time. [`convert_airtable_formula`] returns `None` for anything it
//! cannot faithfully translate, which tells the importer to fall back to
//! the static value Airtable already computed.

use std::collections::BTreeMap;

/// Longest formula text converted, in bytes. The rewrite rescans the
/// whole formula for every call it replaces (quadratic or worse: 210 KB
/// took about a minute), and the text comes from an untrusted schema; a
/// longer formula falls back to Airtable's computed value.
pub const MAX_FORMULA_LEN: usize = 8 * 1024;

/// What a known Airtable function becomes.
#[derive(Clone, Copy)]
enum Mapping {
    /// Same shape in Bases, possibly renamed (`IF` -> `if`).
    Global(&'static str),
    /// `(arg).prop` (`LEN` -> `length`, `YEAR` -> `year`).
    Property(&'static str),
    /// `(arg).method(rest)` (`LOWER` -> `lower`, `ROUND` -> `round`).
    Method(&'static str),
    /// Handled by [`handle_special_case`] (operators, aggregations...).
    Operator,
    /// No Bases equivalent; the formula is not converted at all.
    Unsupported,
    /// Handled by [`handle_special_case`] with shape-dependent outcomes
    /// (`CEILING` with significance, `LAST_MODIFIED_TIME` with a field).
    Special,
}

fn mapping_of(name: &str) -> Mapping {
    match name {
        "IF" => Mapping::Global("if"),
        "NOW" => Mapping::Global("now"),
        "TODAY" => Mapping::Global("today"),
        "MAX" => Mapping::Global("max"),
        "MIN" => Mapping::Global("min"),

        "AND" | "OR" | "NOT" => Mapping::Operator,

        "ABS" => Mapping::Method("abs"),
        // CEILING/FLOOR keep their one-arg form; the significance argument
        // has no Bases equivalent.
        "CEILING" | "FLOOR" => Mapping::Special,
        "ROUND" => Mapping::Method("round"),
        "ROUNDUP" | "ROUNDDOWN" => Mapping::Unsupported,
        "INT" => Mapping::Method("floor"),
        "EVEN" | "ODD" => Mapping::Unsupported,

        "SUM" | "AVERAGE" | "COUNT" | "COUNTA" | "COUNTALL" => Mapping::Operator,

        "TRIM" => Mapping::Method("trim"),
        // Bases has lower() and title() but no uppercase equivalent.
        "UPPER" => Mapping::Unsupported,
        "LOWER" => Mapping::Method("lower"),
        "LEN" => Mapping::Property("length"),

        "CONCATENATE" | "LEFT" | "RIGHT" | "MID" => Mapping::Operator,
        "FIND" | "SEARCH" => Mapping::Unsupported,
        "SUBSTITUTE" | "REPLACE" => Mapping::Operator,
        "REPT" => Mapping::Method("repeat"),
        "ENCODE_URL_COMPONENT" => Mapping::Unsupported,

        "YEAR" => Mapping::Property("year"),
        "MONTH" => Mapping::Property("month"),
        "DAY" => Mapping::Property("day"),
        "HOUR" => Mapping::Property("hour"),
        "MINUTE" => Mapping::Property("minute"),
        "SECOND" => Mapping::Property("second"),
        "WEEKDAY" | "WEEKNUM" => Mapping::Unsupported,

        "DATETIME_FORMAT" => Mapping::Method("format"),
        "DATETIME_PARSE" => Mapping::Unsupported,
        "DATEADD" => Mapping::Operator,
        "DATETIME_DIFF" => Mapping::Unsupported,
        "DATESTR" => Mapping::Special,
        "TIMESTR" => Mapping::Method("time"),

        "IS_BEFORE" | "IS_AFTER" | "IS_SAME" => Mapping::Operator,
        "TONOW" | "FROMNOW" => Mapping::Unsupported,

        "SET_TIMEZONE" | "SET_LOCALE" | "WORKDAY" | "WORKDAY_DIFF" => Mapping::Unsupported,

        "ARRAYJOIN" => Mapping::Method("join"),
        "ARRAYFLATTEN" => Mapping::Method("flat"),
        "ARRAYUNIQUE" => Mapping::Method("unique"),
        "ARRAYCOMPACT" => Mapping::Operator,

        "REGEX_MATCH" => Mapping::Operator,
        "REGEX_EXTRACT" => Mapping::Unsupported,
        "REGEX_REPLACE" => Mapping::Operator,

        "SQRT" | "EXP" | "LOG" | "POWER" => Mapping::Unsupported,
        "MOD" => Mapping::Operator,

        "RECORD_ID" => Mapping::Unsupported,
        "CREATED_TIME" | "LAST_MODIFIED_TIME" => Mapping::Special,

        "VALUE" => Mapping::Global("number"),
        "T" => Mapping::Unsupported,
        // TRUE()/FALSE()/ERROR()/BLANK() become literals before this table
        // is consulted.
        "BLANK" | "ERROR" => Mapping::Operator,
        "ISERROR" => Mapping::Unsupported,
        "SWITCH" | "XOR" => Mapping::Unsupported,

        // Unknown function: not convertible.
        _ => Mapping::Unsupported,
    }
}

/// Whether every function an Airtable formula uses has a Bases mapping.
fn can_convert(airtable_formula: &str) -> bool {
    if airtable_formula.is_empty() {
        return false;
    }
    for (name, _start, _open) in function_calls(airtable_formula) {
        // Literal conversions handled in a dedicated step.
        if matches!(name.as_str(), "TRUE" | "FALSE" | "ERROR" | "BLANK") {
            continue;
        }
        if matches!(mapping_of(&name), Mapping::Unsupported) {
            return false;
        }
    }
    true
}

/// Convert an Airtable formula to Bases formula syntax, every reference a
/// note property. `field_name_by_id` resolves the field ids Airtable
/// formulas reference internally to property names. Returns `None` when the
/// formula cannot be converted.
pub fn convert_airtable_formula(
    airtable_formula: &str,
    field_name_by_id: &BTreeMap<String, String>,
) -> Option<String> {
    convert_with_references(airtable_formula, &|reference| {
        let name = field_name_by_id.get(reference).map(String::as_str);
        format!("note[\"{}\"]", name.unwrap_or(reference))
    })
}

/// [`convert_airtable_formula`] with the Bases expression each
/// `{reference}` becomes supplied by the caller.
pub(crate) fn convert_with_references(
    airtable_formula: &str,
    expression_for: &dyn Fn(&str) -> String,
) -> Option<String> {
    if airtable_formula.len() > MAX_FORMULA_LEN {
        return None;
    }
    let result = airtable_formula.to_string();

    if !can_convert(&result) {
        return None;
    }

    // Step 1: field references {Field Id or Name} -> note["Field Name"].
    let mut result = replace_field_references(&result, expression_for)?;
    if result.len() > MAX_EXPANDED_FORMULA_LEN {
        return None;
    }

    // Step 2: the & concatenation operator becomes + (outside strings).
    result = map_outside_strings(&result, |ch, _, _| {
        if ch == '&' {
            '+'.to_string()
        } else {
            ch.to_string()
        }
    });

    // Step 2.5: Airtable's single = is equality; Bases wants ==. Leave
    // !=, >=, <= and an existing == alone.
    result = map_outside_strings(&result, |ch, i, source| {
        if ch != '=' {
            return ch.to_string();
        }
        // The previous *character*: `i - 1` may sit inside a multibyte one.
        let prev = source[..i].chars().next_back().unwrap_or(' ');
        if matches!(prev, '!' | '>' | '<' | '=') {
            return ch.to_string();
        }
        if source[i + 1..].starts_with('=') {
            return ch.to_string();
        }
        "==".to_string()
    });

    // Step 3: literal-valued functions.
    result = replace_call(&result, "TRUE", &[], "true");
    result = replace_call(&result, "FALSE", &[], "false");
    result = replace_call(&result, "ERROR", &[], "\"!ERROR\"");
    result = replace_call(&result, "BLANK", &[], "\"\"");

    // Step 4: rewrite function calls, one per pass, inside out.
    let max_iterations = 20;
    let mut iterations = 0;
    loop {
        let mut found = None;
        for (name, name_start, open_paren) in function_calls_strict(&result) {
            let mapping = mapping_of(&name);
            if matches!(mapping, Mapping::Unsupported) {
                // can_convert already rejected these; nothing to rewrite.
                continue;
            }
            let Some(close_paren) = find_matching_paren(&result, open_paren) else {
                continue;
            };
            let args_str = &result[open_paren + 1..close_paren];
            let replacement = handle_special_case(&name, args_str)
                .or_else(|| apply_mapping(&name, args_str, mapping));
            if let Some(replacement) = replacement {
                // A global function that keeps its shape (IF -> if) would
                // re-match its own output; a no-op rewrite is not progress.
                if replacement != result[name_start..close_paren + 1] {
                    found = Some((name_start, close_paren + 1, replacement));
                    break;
                }
            }
        }

        match found {
            Some((start, end, replacement)) => {
                result = format!("{}{}{}", &result[..start], replacement, &result[end..]);
            }
            None => break,
        }

        iterations += 1;
        if iterations >= max_iterations {
            // Still making progress at the cap: the formula is only
            // half-translated and would mix syntaxes; bail out.
            return None;
        }
    }

    // A call nothing above could write (`CEILING` with a significance, a
    // wrong argument count) is still Airtable syntax: the file would show an
    // error on every row while the computed value was dropped.
    let code = blank_strings(&result);
    let converted = function_calls_strict(&code)
        .iter()
        .all(|&(_, start, open)| BASES_GLOBALS.contains(&code[start..open].trim_end()));
    converted.then_some(result)
}

/// The global functions [`mapping_of`] writes.
const BASES_GLOBALS: [&str; 6] = ["if", "now", "today", "max", "min", "number"];

/// `source` with the inside of string literals blanked, byte offsets kept.
fn blank_strings(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut quote = None;
    let mut prev = ' ';
    for ch in source.chars() {
        match quote {
            Some(open) if ch == open && prev != '\\' => {
                quote = None;
                out.push(ch);
            }
            Some(_) => out.extend(std::iter::repeat_n(' ', ch.len_utf8())),
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
                out.push(ch);
            }
        }
        prev = ch;
    }
    out
}

/// Apply the generic global/property/method shapes for a mapping.
fn apply_mapping(_name: &str, args_str: &str, mapping: Mapping) -> Option<String> {
    match mapping {
        Mapping::Global(target) => {
            let args = parse_arguments(args_str);
            Some(format!("{}({})", target, args.join(", ")))
        }
        Mapping::Property(prop) => {
            let args = parse_arguments(args_str);
            if args.len() == 1 {
                Some(format!("({}).{}", args[0], prop))
            } else {
                None
            }
        }
        Mapping::Method(method) => {
            let args = parse_arguments(args_str);
            let (obj, rest) = match args.split_first() {
                Some((obj, rest)) => (obj, rest),
                None => return None,
            };
            Some(format!("({}).{}({})", obj, method, rest.join(", ")))
        }
        _ => None,
    }
}

/// Strip surrounding quotes from a literal argument.
fn unquote(arg: &str) -> &str {
    let trimmed = arg.trim();
    if (trimmed.starts_with('"') && trimmed.ends_with('"') && trimmed.len() >= 2)
        || (trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2)
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    }
}

/// Shape-dependent conversions. `None` means "no special handling; use the
/// generic mapping" (or the argument shape is wrong, which also refuses).
fn handle_special_case(name: &str, args_str: &str) -> Option<String> {
    let args = parse_arguments(args_str);
    match name {
        // AND(a, b, ...) -> ((a).isTruthy() && (b).isTruthy())
        "AND" if !args.is_empty() => {
            let parts: Vec<String> = args.iter().map(|a| format!("({a}).isTruthy()")).collect();
            Some(format!("({})", parts.join(" && ")))
        }
        "OR" if !args.is_empty() => {
            let parts: Vec<String> = args.iter().map(|a| format!("({a}).isTruthy()")).collect();
            Some(format!("({})", parts.join(" || ")))
        }
        "NOT" if args.len() == 1 => Some(format!("!({}).isTruthy()", args[0])),

        "CEILING" if args.len() == 1 => Some(format!("({}).ceil()", args[0])),
        "FLOOR" if args.len() == 1 => Some(format!("({}).floor()", args[0])),

        "DATESTR" if args.len() == 1 => Some(format!("({}).format(\"YYYY-MM-DD\")", args[0])),
        "CREATED_TIME" if args.is_empty() => Some("file.ctime".to_string()),
        "LAST_MODIFIED_TIME" if args.is_empty() => Some("file.mtime".to_string()),

        "SUM" if !args.is_empty() => Some(format!("[{}].flat().sum()", args.join(", "))),
        "AVERAGE" if !args.is_empty() => Some(format!("[{}].flat().mean()", args.join(", "))),
        "COUNT" if !args.is_empty() => Some(format!(
            "[{}].flat().filter(value.isType(\"number\")).length",
            args.join(", ")
        )),
        "COUNTA" if !args.is_empty() => Some(format!(
            "[{}].flat().filter(!value.isEmpty()).length",
            args.join(", ")
        )),
        "COUNTALL" if !args.is_empty() => Some(format!("[{}].flat().length", args.join(", "))),

        "CONCATENATE" if !args.is_empty() => Some(format!("({})", args.join(" + "))),

        "LEFT" if args.len() == 2 => Some(format!("({}).slice(0, {})", args[0], args[1])),
        "RIGHT" if args.len() == 2 => Some(format!("({}).slice(-({}))", args[0], args[1])),
        "MID" if args.len() == 3 => Some(format!(
            "({}).slice(({}) - 1, ({}) - 1 + ({}))",
            args[0], args[1], args[1], args[2]
        )),

        "SUBSTITUTE" if args.len() == 3 => {
            Some(format!("({}).replace({}, {})", args[0], args[1], args[2]))
        }
        "REPLACE" if args.len() == 4 => Some(format!(
            "({}).slice(0, ({}) - 1) + ({}) + ({}).slice(({}) - 1 + ({}))",
            args[0], args[1], args[3], args[0], args[1], args[2]
        )),

        "MOD" if args.len() == 2 => Some(format!("({} % {})", args[0], args[1])),

        "DATEADD" if args.len() == 3 => {
            let unit = unquote(&args[2]);
            let mapped = match unit.to_ascii_lowercase().as_str() {
                "years" | "year" => "y",
                "months" | "month" => "M",
                "weeks" | "week" => "w",
                "days" | "day" => "d",
                "hours" | "hour" => "h",
                "minutes" | "minute" => "m",
                "seconds" | "second" => "s",
                other => return Some(format!("({}) + '{}{}'", args[0], args[1], other)),
            };
            Some(format!("({}) + '{}{}'", args[0], args[1], mapped))
        }

        "IS_BEFORE" if args.len() == 2 => Some(format!("({} < {})", args[0], args[1])),
        "IS_AFTER" if args.len() == 2 => Some(format!("({} > {})", args[0], args[1])),
        "IS_SAME" if args.len() >= 2 => Some(format!("({} == {})", args[0], args[1])),

        "ARRAYCOMPACT" if args.len() == 1 => {
            Some(format!("({}).filter(!value.isEmpty())", args[0]))
        }

        "REGEX_MATCH" if args.len() == 2 => {
            let pattern = unquote(&args[1]);
            Some(format!("/{}/.matches({})", pattern, args[0]))
        }
        "REGEX_REPLACE" if args.len() == 3 => {
            let pattern = unquote(&args[1]);
            Some(format!(
                "({}).replace(/{}/g, {})",
                args[0], pattern, args[2]
            ))
        }

        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Formula text scanning (port of formula-utils.ts)
// ---------------------------------------------------------------------------

/// Function-call candidates in `source`: `(NAME, name_start, open_paren)`
/// for every `NAME (` shape, uppercased, without the strict lookbehind.
/// Used by `can_convert`, which matches the reference's loose pattern.
fn function_calls(source: &str) -> Vec<(String, usize, usize)> {
    function_calls_impl(source, false)
}

/// Function calls not preceded by `.` or a word character (the reference's
/// strict pattern, so `.filter(` is never mistaken for a call).
fn function_calls_strict(source: &str) -> Vec<(String, usize, usize)> {
    function_calls_impl(source, true)
}

fn function_calls_impl(source: &str, strict: bool) -> Vec<(String, usize, usize)> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        // A name starts with a letter or underscore.
        if !(bytes[i] == b'_' || bytes[i].is_ascii_alphabetic()) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric()) {
            i += 1;
        }
        let name = &source[start..i];
        // Optional whitespace, then an open paren.
        let mut j = i;
        while j < bytes.len() && (bytes[j] == b' ' || bytes[j] == b'\t') {
            j += 1;
        }
        if j < bytes.len() && bytes[j] == b'(' {
            let preceded_ok = !strict
                || start == 0
                || !matches!(
                    bytes[start - 1],
                    b'.' | b'_' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9'
                );
            if preceded_ok {
                out.push((name.to_ascii_uppercase(), start, j));
            }
        }
    }
    out
}

pub(crate) const MAX_EXPANDED_FORMULA_LEN: usize = 32 * 1024;
const MAX_CALL_REPLACEMENTS: usize = 256;

/// Replace `NAME()` calls with no arguments by a literal.
fn replace_call(source: &str, name: &str, args: &[&str], literal: &str) -> String {
    let mut result = source.to_string();
    let mut replaced = true;
    let mut count = 0usize;
    while replaced && count < MAX_CALL_REPLACEMENTS {
        replaced = false;
        for (candidate, name_start, open) in function_calls_strict(&result) {
            if candidate != name {
                continue;
            }
            let Some(close) = find_matching_paren(&result, open) else {
                continue;
            };
            let inner = result[open + 1..close].trim();
            let expected = args.join(", ");
            if inner == expected {
                let new_len = result
                    .len()
                    .saturating_sub(close + 1 - name_start)
                    .saturating_add(literal.len());
                if new_len > MAX_EXPANDED_FORMULA_LEN {
                    return result;
                }
                result = format!(
                    "{}{}{}",
                    &result[..name_start],
                    literal,
                    &result[close + 1..]
                );
                replaced = true;
                count += 1;
                break;
            }
        }
    }
    result
}

/// Rewrite a formula character by character, leaving string literals
/// untouched (`mapOutsideStrings`).
fn map_outside_strings(source: &str, replace: impl Fn(char, usize, &str) -> String) -> String {
    let mut result = String::with_capacity(source.len());
    let mut in_string = false;
    let mut string_char = ' ';
    for (i, ch) in source.char_indices() {
        if in_string {
            result.push(ch);
            let escaped = i > 0 && source[..i].ends_with('\\');
            if ch == string_char && !escaped {
                in_string = false;
            }
        } else if ch == '"' || ch == '\'' {
            in_string = true;
            string_char = ch;
            result.push(ch);
        } else {
            result.push_str(&replace(ch, i, source));
        }
    }
    result
}

/// The `{Field Id or Name}` references of a formula.
pub(crate) fn field_references(formula: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = formula;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        out.push(&rest[open + 1..open + close]);
        rest = &rest[open + close + 1..];
    }
    out
}

/// Replace `{Field Id or Name}` references with the expression
/// `expression_for` gives (such as `note["Field Name"]`).
fn replace_field_references(
    formula: &str,
    expression_for: &dyn Fn(&str) -> String,
) -> Option<String> {
    let mut out = String::with_capacity(formula.len());
    let mut rest = formula;
    while let Some(open) = rest.find('{') {
        let Some(close_rel) = rest[open..].find('}') else {
            break;
        };
        let close = open + close_rel;
        out.push_str(&rest[..open]);
        let expression = expression_for(&rest[open + 1..close]);
        if out.len().saturating_add(expression.len()) > MAX_EXPANDED_FORMULA_LEN {
            return None;
        }
        out.push_str(&expression);
        rest = &rest[close + 1..];
    }
    if out.len().saturating_add(rest.len()) > MAX_EXPANDED_FORMULA_LEN {
        return None;
    }
    out.push_str(rest);
    Some(out)
}

/// Split a function call's argument list on top-level commas
/// (`parseArguments`): commas inside nested calls, brackets, or string
/// literals belong to those.
pub fn parse_arguments(args_str: &str) -> Vec<String> {
    if args_str.trim().is_empty() {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut string_char = ' ';
    let chars: Vec<(usize, char)> = args_str.char_indices().collect();
    for (idx, ch) in &chars {
        let idx = *idx;
        let ch = *ch;
        if in_string {
            current.push(ch);
            let escaped = idx > 0 && args_str[..idx].ends_with('\\');
            if ch == string_char && !escaped {
                in_string = false;
            }
        } else {
            match ch {
                '"' | '\'' => {
                    in_string = true;
                    string_char = ch;
                    current.push(ch);
                }
                '(' | '[' => {
                    depth += 1;
                    current.push(ch);
                }
                ')' | ']' => {
                    depth -= 1;
                    current.push(ch);
                }
                ',' if depth == 0 => {
                    args.push(current.trim().to_string());
                    current.clear();
                }
                _ => current.push(ch),
            }
        }
    }
    if !current.trim().is_empty() {
        args.push(current.trim().to_string());
    }
    args
}

/// Find the `)` matching the `(` at `open_pos`; `-1`.. none (`findMatchingParen`).
pub fn find_matching_paren(source: &str, open_pos: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut depth = 1i32;
    let mut in_string = false;
    let mut string_char = b' ';
    for i in open_pos + 1..bytes.len() {
        let ch = bytes[i];
        let prev = if i > 0 { bytes[i - 1] } else { 0 };
        if in_string {
            if ch == string_char && prev != b'\\' {
                in_string = false;
            }
        } else {
            match ch {
                b'"' | b'\'' => {
                    in_string = true;
                    string_char = ch;
                }
                b'(' => depth += 1,
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value as Json};

    fn names() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("fldABC123".to_string(), "Due date".to_string()),
            ("fldA".to_string(), "A".to_string()),
            ("fldB".to_string(), "B".to_string()),
            ("fldC".to_string(), "C".to_string()),
            ("fldD".to_string(), "D".to_string()),
            ("fldName".to_string(), "Name".to_string()),
            ("fldDone".to_string(), "Done".to_string()),
            ("fldN".to_string(), "N".to_string()),
            ("fldS".to_string(), "S".to_string()),
            ("fldTags".to_string(), "Tags".to_string()),
            ("fldDate".to_string(), "Date".to_string()),
            ("fldEmail".to_string(), "Email".to_string()),
            ("fldPrice".to_string(), "Price".to_string()),
            ("fldQty".to_string(), "Qty".to_string()),
        ])
    }

    fn convert(formula: &str) -> Option<String> {
        convert_airtable_formula(formula, &names())
    }

    #[test]
    fn converts_field_references() {
        assert_eq!(convert("{Name}").unwrap(), "note[\"Name\"]");
        assert_eq!(convert("{fldABC123}").unwrap(), "note[\"Due date\"]");
        // An unmapped id stays as it stands.
        assert_eq!(convert("{fldUnknown}").unwrap(), "note[\"fldUnknown\"]");
    }

    #[test]
    fn concatenation_becomes_plus() {
        assert_eq!(
            convert("{Name} & \" \" & {Name}").as_deref(),
            Some("note[\"Name\"] + \" \" + note[\"Name\"]")
        );
        // & inside a string literal stays.
        assert_eq!(convert("\"A & B\"").as_deref(), Some("\"A & B\""));
    }

    #[test]
    fn equality_operator_doubles() {
        assert_eq!(
            convert("{S} = \"Done\"").as_deref(),
            Some("note[\"S\"] == \"Done\"")
        );
        assert_eq!(convert("{A} != {B}").unwrap(), "note[\"A\"] != note[\"B\"]");
        assert_eq!(convert("{A} >= {B}").unwrap(), "note[\"A\"] >= note[\"B\"]");
        assert_eq!(convert("{A} <= {B}").unwrap(), "note[\"A\"] <= note[\"B\"]");
        assert_eq!(convert("\"a = b\"").as_deref(), Some("\"a = b\""));
    }

    #[test]
    fn converts_if_which_rewrites_to_same_shaped_global() {
        assert_eq!(
            convert("IF({Done}, \"yes\", \"no\")").as_deref(),
            Some("if(note[\"Done\"], \"yes\", \"no\")")
        );
    }

    #[test]
    fn converts_nested_calls() {
        assert_eq!(
            convert("IF(AND({A},{B}), LOWER({C}), TRIM({D}))").as_deref(),
            Some(
                "if(((note[\"A\"]).isTruthy() && (note[\"B\"]).isTruthy()), (note[\"C\"]).lower(), (note[\"D\"]).trim())"
            )
        );
        assert_eq!(
            convert("LOWER(TRIM({Name}))").as_deref(),
            Some("((note[\"Name\"]).trim()).lower()")
        );
    }

    #[test]
    fn string_methods_and_properties() {
        assert_eq!(
            convert("LOWER({Name})").as_deref(),
            Some("(note[\"Name\"]).lower()")
        );
        assert_eq!(
            convert("TRIM({Name})").as_deref(),
            Some("(note[\"Name\"]).trim()")
        );
        assert_eq!(
            convert("LEN({Name})").as_deref(),
            Some("(note[\"Name\"]).length")
        );
    }

    #[test]
    fn logical_functions_use_istruthy() {
        assert_eq!(
            convert("AND({A}, {B})").as_deref(),
            Some("((note[\"A\"]).isTruthy() && (note[\"B\"]).isTruthy())")
        );
        assert_eq!(
            convert("OR({A}, {B})").as_deref(),
            Some("((note[\"A\"]).isTruthy() || (note[\"B\"]).isTruthy())")
        );
        assert_eq!(
            convert("NOT({A})").as_deref(),
            Some("!(note[\"A\"]).isTruthy()")
        );
    }

    #[test]
    fn aggregations_become_array_methods() {
        assert_eq!(
            convert("SUM({A}, {B})").as_deref(),
            Some("[note[\"A\"], note[\"B\"]].flat().sum()")
        );
        assert_eq!(
            convert("AVERAGE({A}, {B})").as_deref(),
            Some("[note[\"A\"], note[\"B\"]].flat().mean()")
        );
        assert_eq!(
            convert("COUNT({A})").as_deref(),
            Some("[note[\"A\"]].flat().filter(value.isType(\"number\")).length")
        );
        assert_eq!(
            convert("COUNTA({A})").as_deref(),
            Some("[note[\"A\"]].flat().filter(!value.isEmpty()).length")
        );
        assert_eq!(
            convert("COUNTALL({A})").as_deref(),
            Some("[note[\"A\"]].flat().length")
        );
    }

    #[test]
    fn number_functions() {
        assert_eq!(convert("ABS({N})").as_deref(), Some("(note[\"N\"]).abs()"));
        assert_eq!(
            convert("INT({N})").as_deref(),
            Some("(note[\"N\"]).floor()")
        );
        assert_eq!(
            convert("ROUND({Price}, 2)").as_deref(),
            Some("(note[\"Price\"]).round(2)")
        );
        assert_eq!(convert("MOD({A}, 2)").as_deref(), Some("(note[\"A\"] % 2)"));
        assert_eq!(
            convert("CEILING({N})").as_deref(),
            Some("(note[\"N\"]).ceil()")
        );
        assert_eq!(
            convert("FLOOR({N})").as_deref(),
            Some("(note[\"N\"]).floor()")
        );
    }

    #[test]
    fn date_extraction_becomes_properties() {
        assert_eq!(
            convert("YEAR({Date})").as_deref(),
            Some("(note[\"Date\"]).year")
        );
        assert_eq!(
            convert("MONTH({Date})").as_deref(),
            Some("(note[\"Date\"]).month")
        );
    }

    #[test]
    fn dateadd_units_map_to_shorthand() {
        assert_eq!(
            convert("DATEADD({Date}, 7, \"days\")").as_deref(),
            Some("(note[\"Date\"]) + '7d'")
        );
        assert_eq!(
            convert("DATEADD({Date}, 3, \"months\")").as_deref(),
            Some("(note[\"Date\"]) + '3M'")
        );
    }

    #[test]
    fn date_comparisons_become_operators() {
        assert_eq!(
            convert("IS_BEFORE({A}, {B})").as_deref(),
            Some("(note[\"A\"] < note[\"B\"])")
        );
        assert_eq!(
            convert("IS_AFTER({A}, {B})").as_deref(),
            Some("(note[\"A\"] > note[\"B\"])")
        );
    }

    #[test]
    fn array_functions() {
        assert_eq!(
            convert("ARRAYJOIN({Tags}, \", \")").as_deref(),
            Some("(note[\"Tags\"]).join(\", \")")
        );
        assert_eq!(
            convert("ARRAYUNIQUE({Tags})").as_deref(),
            Some("(note[\"Tags\"]).unique()")
        );
        assert_eq!(
            convert("ARRAYCOMPACT({Tags})").as_deref(),
            Some("(note[\"Tags\"]).filter(!value.isEmpty())")
        );
    }

    #[test]
    fn regex_functions() {
        assert_eq!(
            convert("REGEX_MATCH({Email}, \"@\")").as_deref(),
            Some("/@/.matches(note[\"Email\"])")
        );
        assert_eq!(
            convert("REGEX_REPLACE({Name}, \"[0-9]+\", \"\")").as_deref(),
            Some("(note[\"Name\"]).replace(/[0-9]+/g, \"\")")
        );
        assert_eq!(convert("REGEX_EXTRACT({A}, \"x\")"), None);
    }

    #[test]
    fn substring_functions() {
        assert_eq!(
            convert("LEFT({Name}, 3)").as_deref(),
            Some("(note[\"Name\"]).slice(0, 3)")
        );
        assert_eq!(
            convert("RIGHT({Name}, 3)").as_deref(),
            Some("(note[\"Name\"]).slice(-(3))")
        );
        assert_eq!(
            convert("MID({Name}, 2, 3)").as_deref(),
            Some("(note[\"Name\"]).slice((2) - 1, (2) - 1 + (3))")
        );
    }

    #[test]
    fn literal_valued_functions() {
        assert_eq!(convert("TRUE()").as_deref(), Some("true"));
        assert_eq!(convert("FALSE()").as_deref(), Some("false"));
        assert_eq!(convert("BLANK()").as_deref(), Some("\"\""));
        assert_eq!(convert("ERROR()").as_deref(), Some("\"!ERROR\""));
    }

    #[test]
    fn unsupported_functions_return_none() {
        for formula in [
            "UPPER({Name})",
            "SQRT({N})",
            "SWITCH({A}, 1, \"a\")",
            "FIND(\"x\", {A})",
            "RECORD_ID()",
            "TOTALLY_MADE_UP({A})",
            // Known functions in a shape Bases has no equivalent for.
            "CEILING({N}, 2)",
            "FLOOR({N}, 2)",
            "IF({Done}, CEILING({N}, 2), 0)",
            "LAST_MODIFIED_TIME({A})",
            "SUBSTITUTE({A}, \"x\", \"y\", 1)",
        ] {
            assert_eq!(convert(formula), None, "{formula} should not convert");
        }
    }

    #[test]
    fn never_leaves_field_brace_syntax_behind() {
        for formula in [
            "IF({Done}, LOWER({A}), TRIM({B}))",
            "{A} & \" \" & {B}",
            "SUM({A}, {B})",
            "ARRAYJOIN(ARRAYUNIQUE({Tags}), \", \")",
        ] {
            let converted = convert(formula).expect(formula);
            assert!(
                !converted.contains('{'),
                "{formula} left braces: {converted}"
            );
        }
    }

    #[test]
    fn function_names_inside_strings_are_not_calls_left_over() {
        assert_eq!(
            convert("{Name} & \" LEFT (\u{e9})\"").as_deref(),
            Some("note[\"Name\"] + \" LEFT (\u{e9})\"")
        );
    }

    #[test]
    fn formulas_without_functions_pass_through() {
        assert_eq!(
            convert("{Qty} * {Price}").as_deref(),
            Some("note[\"Qty\"] * note[\"Price\"]")
        );
    }

    #[test]
    fn deeply_nested_formulas_bail_out() {
        // 30 nested TRIMs exceed the rewrite budget; refuse rather than
        // emit a half-translated formula.
        let mut formula = String::from("{Name}");
        for _ in 0..30 {
            formula = format!("TRIM({formula})");
        }
        assert_eq!(convert(&formula), None);
    }

    #[test]
    fn argument_parser_respects_strings_and_nesting() {
        assert_eq!(
            parse_arguments("\"a, b\", IF(1, 2, 3), c"),
            vec!["\"a, b\"", "IF(1, 2, 3)", "c"]
        );
        assert!(parse_arguments("  ").is_empty());
    }

    #[test]
    fn matching_paren_finds_the_pair() {
        let source = "IF(AND({A}, {B}), 1, 2)";
        let open = source.find('(').unwrap();
        assert_eq!(find_matching_paren(source, open), Some(source.len() - 1));
        assert_eq!(find_matching_paren("IF(unclosed", 2), None);
    }

    #[test]
    fn json_helpers() {
        // The converter works on plain strings; this only asserts the
        // module compiles against the Json alias used by table_formulas.
        let _value: Json = json!({"formula": "LOWER({fldName})"});
    }
}
