//! Notion formula conversion to the destination vault's Bases formula
//! syntax (port of the reference `formula-converter.ts` + the shared
//! string scanning from `formula-utils.ts`).
//!
//! The scan walks expressions while tracking string literals, so a comma,
//! parenthesis, or operator inside `"..."` is never mistaken for syntax.

use serde_json::Value as Json;

/// What kind of destination construct a Notion function maps to.
#[derive(Clone, Copy, PartialEq)]
enum FunctionKind {
    /// Same shape in both languages, optionally renamed (`toNumber` -> `number`).
    Global,
    /// `length(x)` -> `(x).length`.
    Property(&'static str),
    /// `contains(x, y)` -> `(x).contains(y)`.
    Method(&'static str),
    /// `add(a, b)` -> `(a + b)`, `at(list, i)` -> `(list)[i]`.
    Operator,
}

fn function_mapping(name: &str) -> Option<FunctionKind> {
    use FunctionKind::*;
    Some(match name {
        "if" | "now" | "today" => Global,
        "toNumber" => Global, // renamed to `number` below via RENAMED_GLOBALS
        "parseDate" => Global,
        "length" => Property("length"),
        "format" => Method("toString"),
        "contains" => Method("contains"),
        "lower" => Method("lower"),
        "upper" => Method("upper"),
        "replace" => Method("replace"),
        "substring" => Method("slice"),
        "reverse" => Method("reverse"),
        "sort" => Method("sort"),
        "unique" => Method("unique"),
        "flat" => Method("flat"),
        "join" => Method("join"),
        "includes" => Method("contains"),
        "slice" => Method("slice"),
        "map" => Method("map"),
        "filter" => Method("filter"),
        "abs" => Method("abs"),
        "ceil" => Method("ceil"),
        "floor" => Method("floor"),
        "round" => Method("round"),
        "formatDate" => Method("format"),
        "date" => Property("day"),
        "year" => Property("year"),
        "month" => Property("month"),
        "hour" => Property("hour"),
        "minute" => Property("minute"),
        "at" | "first" | "last" | "add" | "subtract" | "multiply" | "divide" | "mod" | "equal"
        | "unequal" => Operator,
        _ => return None,
    })
}

/// Globals whose destination name differs.
fn renamed_global(name: &str) -> Option<&'static str> {
    match name {
        "toNumber" => Some("number"),
        "parseDate" => Some("date"),
        _ => None,
    }
}

/// Notion functions no destination equivalent exists for (or whose syntax
/// cannot be produced here). Any of these in an expression disqualifies
/// it from conversion.
const UNSUPPORTED: [&str; 36] = [
    "sqrt",
    "exp",
    "ln",
    "log10",
    "log2",
    "sign",
    "cbrt",
    "pi",
    "e",
    "pow",
    "replaceAll",
    "match",
    "repeat",
    "split",
    "trim",
    "style",
    "unstyle",
    "empty",
    "ifs",
    "dateBetween",
    "dateRange",
    "dateStart",
    "dateEnd",
    "timestamp",
    "fromTimestamp",
    "day",
    "week",
    "name",
    "email",
    "find",
    "findIndex",
    "some",
    "every",
    "let",
    "lets",
    "id",
];

/// The reference also never converts Notion's `link()` (different
/// parameters than the destination's).
const UNSUPPORTED_EXTRAS: [&str; 1] = ["link"];

/// Aggregations the reference handles as list methods (`.flat().sum()`),
/// so they are not blockers.
fn handled_specially(name: &str) -> bool {
    matches!(name, "sum" | "mean" | "median" | "max" | "min")
}

/// Longest formula text converted, in bytes.
pub const MAX_FORMULA_LEN: usize = 8 * 1024;

/// Notion methods that mean the same, under the same name, in the
/// destination. `map` and `filter` are absent: their `current` is only
/// renamed in the call form.
const SHARED_METHODS: [&str; 15] = [
    "abs", "ceil", "contains", "flat", "floor", "join", "length", "lower", "replace", "reverse",
    "round", "slice", "sort", "unique", "upper",
];

/// Calls that are already destination syntax: never rewritten, and no sign
/// of an unfinished conversion.
fn is_destination_global(name: &str) -> bool {
    matches!(name, "if" | "now" | "today" | "number")
}

/// Whether every function call in a Notion formula has a destination
/// equivalent, and nothing else in it is Notion-only syntax.
pub fn can_convert(notion_formula: &str) -> bool {
    // Every pass below rescans the formula per call it finds (cubic for
    // `parseDate`-heavy text: 135 KB took over 20 s). The text comes from
    // an untrusted schema; past the cap the stored value is used instead.
    if notion_formula.is_empty() || notion_formula.len() > MAX_FORMULA_LEN {
        return false;
    }
    if has_notion_only_syntax(notion_formula) {
        return false;
    }
    let mut from = 0;
    while let Some((start, name)) = next_call(notion_formula, from) {
        from = start + name.len() + 1;
        if name == "prop"
            || handled_specially(name)
            // Functions with dedicated rewrites in `replacement_for`.
            || matches!(name, "test" | "dateAdd" | "dateSubtract")
        {
            continue;
        }
        if function_mapping(name).is_some() {
            continue;
        }
        if UNSUPPORTED.contains(&name) || UNSUPPORTED_EXTRAS.contains(&name) {
            return false;
        }
        // Unknown function.
        return false;
    }
    true
}

/// Operators, words, and methods outside string literals that the
/// destination does not know. Passed through, they make the whole column
/// an error, where the stored value would have been right.
fn has_notion_only_syntax(formula: &str) -> bool {
    let bytes = formula.as_bytes();
    let mut string_char = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(quote) = string_char {
            if b == quote && !prev_is_escape(bytes, i) {
                string_char = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => string_char = Some(b),
            // Ternary, power, and a property placeholder left unresolved.
            b'?' | b'^' | b'{' => return true,
            // A comment.
            b'/' if bytes.get(i + 1) == Some(&b'*') => return true,
            _ if b.is_ascii_alphabetic() || b == b'_' => {
                let start = i;
                while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                let word = &formula[start..i];
                let is_member = formula[..start].trim_end().ends_with('.');
                let is_call = formula[i..].trim_start().starts_with('(');
                let unknown = if is_member {
                    is_call && !SHARED_METHODS.contains(&word)
                } else {
                    matches!(word, "and" | "or" | "not")
                };
                if unknown {
                    return true;
                }
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// The expression string of a Notion formula property config.
pub fn formula_expression(config: &Json) -> Option<&str> {
    config.get("expression").and_then(Json::as_str)
}

/// Convert a Notion formula into the destination formula syntax. `None`
/// when any part has no equivalent. `properties` is the data source
/// schema, used to resolve the API's property-id placeholders to names.
pub fn convert(notion_formula: &str, properties: Option<&Json>) -> Option<String> {
    // Step 0: API property-id placeholders -> prop("Name").
    let mut result = match properties {
        Some(properties) => resolve_property_placeholders(notion_formula, properties),
        None => notion_formula.to_string(),
    };

    if !can_convert(&result) {
        return None;
    }

    // Step 1: prop("X") -> note["X"].
    result = rewrite_prop_calls(&result);
    // Step 1.2: `.length()` method -> `.length` property.
    result = rewrite_length_calls(&result);

    // Step 1.5: stash parseDate(...) arguments behind paren-free
    // placeholders so the later date() -> .day rewrite cannot misfire on
    // them; restored at the end.
    let mut parse_date_args: Vec<String> = Vec::new();
    result = stash_parse_dates(&result, &mut parse_date_args);

    // Step 2: rewrite the calls left to right. Everything before `from` is
    // finished, so the text is walked once however many calls it holds. A
    // call without a replacement ends the conversion: left in place it
    // would make the column an error.
    let mut patterns: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some((start, name)) = next_call(&result, from) {
        let open = start + name.len();
        if is_destination_global(name) {
            from = open + 1;
            continue;
        }
        let close = find_matching_paren(&result, open)?;
        let args_str = &result[open + 1..close];
        let args = parse_arguments(args_str);
        let replacement = replacement_for(name, &args, args_str, &mut patterns)?;
        result.replace_range(start..close + 1, &replacement);
        from = start;
    }

    // Step 3: restore the parseDate arguments as date(...) calls, now that
    // every date() has become a .day property access.
    for (index, args) in parse_date_args.iter().enumerate() {
        // The arguments were not rewritten, so a call in them is unfinished.
        let mut from = 0;
        while let Some((start, name)) = next_call(args, from) {
            if !is_destination_global(name) {
                return None;
            }
            from = start + name.len() + 1;
        }
        result = result.replace(&format!("__PARSEDATE_{index}__"), &format!("date({args})"));
    }
    for (index, pattern) in patterns.iter().enumerate() {
        result = result.replace(&format!("__PATTERN_{index}__"), pattern);
    }

    Some(result)
}

/// Rewrite `{{notion:block_property:{id}:{...}}}` placeholders into
/// `prop("Name")` using the data source schema; unknown ids are kept.
pub fn resolve_property_placeholders(formula: &str, properties: &Json) -> String {
    let marker = "{{notion:block_property:";
    let mut out = String::with_capacity(formula.len());
    let mut rest = formula;
    while let Some(start) = rest.find(marker) {
        let after = &rest[start + marker.len()..];
        let Some(end) = after.find("}}") else {
            out.push_str(rest);
            return out;
        };
        let inner = &after[..end];
        let property_id = inner.split(':').next().unwrap_or("");
        out.push_str(&rest[..start]);
        let resolved = properties
            .as_object()
            .and_then(|props| {
                props
                    .values()
                    .find(|prop| prop.get("id").and_then(Json::as_str) == Some(property_id))
            })
            .and_then(|prop| prop.get("name").and_then(Json::as_str))
            .map(|name| format!("prop(\"{name}\")"));
        match resolved {
            Some(text) => out.push_str(&text),
            None => out.push_str(&rest[start..start + marker.len() + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// `prop("X")` -> `note["X"]`.
fn rewrite_prop_calls(formula: &str) -> String {
    let mut out = String::with_capacity(formula.len());
    let bytes = formula.as_bytes();
    let mut i = 0;
    while i < formula.len() {
        let starts_ident = i == 0
            || !(bytes[i - 1].is_ascii_alphanumeric()
                || bytes[i - 1] == b'_'
                || bytes[i - 1] == b'.');
        if starts_ident && formula[i..].starts_with("prop") {
            // `prop` followed by whitespace + ("...")
            let mut j = i + 4;
            while j < formula.len() && formula.as_bytes()[j].is_ascii_whitespace() {
                j += 1;
            }
            if formula[j..].starts_with("(") {
                let mut k = j + 1;
                while k < formula.len() && formula.as_bytes()[k].is_ascii_whitespace() {
                    k += 1;
                }
                if formula[k..].starts_with('"') {
                    if let Some(rel) = formula[k + 1..].find('"') {
                        let close = k + 1 + rel + 1;
                        let mut m = close;
                        while m < formula.len() && formula.as_bytes()[m].is_ascii_whitespace() {
                            m += 1;
                        }
                        if formula[m..].starts_with(')') {
                            let name = &formula[k + 1..k + 1 + rel];
                            out.push_str(&format!("note[\"{name}\"]"));
                            i = m + 1;
                            continue;
                        }
                    }
                }
            }
        }
        let ch = formula[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// `.length()` -> `.length` (whitespace-tolerant).
fn rewrite_length_calls(formula: &str) -> String {
    let mut out = formula.to_string();
    let mut search_from = 0;
    while let Some(found) = out[search_from..].find(".length") {
        let at = search_from + found;
        let mut end = at + ".length".len();
        while end < out.len() && out.as_bytes()[end].is_ascii_whitespace() {
            end += 1;
        }
        if out[end..].starts_with("()") {
            out.replace_range(at..end + 2, ".length");
            search_from = at + ".length".len();
        } else {
            search_from = at + ".length".len();
        }
    }
    out
}

/// Replace `parseDate(args)` with `__PARSEDATE_N__` placeholders.
fn stash_parse_dates(formula: &str, stash: &mut Vec<String>) -> String {
    let mut out = formula.to_string();
    let mut from = 0;
    while let Some((start, name)) = next_call(&out, from) {
        let open = start + name.len();
        from = open + 1;
        if name != "parseDate" {
            continue;
        }
        let Some(close) = find_matching_paren(&out, open) else {
            continue;
        };
        stash.push(out[open + 1..close].to_string());
        let placeholder = format!("__PARSEDATE_{}__", stash.len() - 1);
        out.replace_range(start..close + 1, &placeholder);
        from = start + placeholder.len();
    }
    out
}

/// The text between the quotes of a string literal, `None` for anything
/// else.
fn string_literal(text: &str) -> Option<&str> {
    let text = text.trim();
    ['"', '\'']
        .iter()
        .find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote))
}

/// Escape each `/` that would end a regex literal early.
fn escape_slashes(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len());
    let mut escaped = false;
    for ch in pattern.chars() {
        if ch == '/' && !escaped {
            out.push('\\');
        }
        escaped = ch == '\\' && !escaped;
        out.push(ch);
    }
    out
}

/// Replacement text for one convertible function call, if any. Regex text
/// goes to `patterns` behind a placeholder, so the scan never reads a
/// pattern's parentheses or quotes as formula syntax.
fn replacement_for(
    name: &str,
    args: &[String],
    args_str: &str,
    patterns: &mut Vec<String>,
) -> Option<String> {
    // test(string, pattern) -> /pattern/.matches(string)
    if name == "test" {
        if args.len() != 2 {
            return None;
        }
        // A computed pattern has no regex literal, and `//` is a comment.
        let pattern = string_literal(&args[1]).filter(|p| !p.is_empty())?;
        patterns.push(escape_slashes(pattern));
        return Some(format!(
            "/__PATTERN_{}__/.matches({})",
            patterns.len() - 1,
            args[0]
        ));
    }

    // sum/mean/median/max/min -> [args...].flat().name()
    if handled_specially(name) {
        if !args.is_empty() {
            return Some(format!("[{}].flat().{name}()", args.join(", ")));
        }
        return None;
    }

    // dateAdd(date, amount, unit) / dateSubtract(...) -> date ± 'amount+unit'
    if name == "dateAdd" || name == "dateSubtract" {
        let operator = if name == "dateAdd" { "+" } else { "-" };
        return convert_date_arithmetic(args_str, operator);
    }

    match function_mapping(name)? {
        FunctionKind::Global => {
            renamed_global(name).map(|dest_name| format!("{}({})", dest_name, args.join(", ")))
        }
        FunctionKind::Property(property) => {
            if args.len() == 1 {
                Some(format!("({}).{}", args[0], property))
            } else {
                None
            }
        }
        FunctionKind::Method(method) => {
            if args.is_empty() {
                return None;
            }
            let mut method_args: Vec<String> = args[1..].to_vec();
            if name == "map" || name == "filter" {
                // The iteration variable is `value` in the destination.
                method_args = method_args
                    .iter()
                    .map(|arg| replace_word(arg, "current", "value"))
                    .collect();
            }
            if method_args.is_empty() {
                Some(format!("({}).{}()", args[0], method))
            } else {
                Some(format!(
                    "({}).{}({})",
                    args[0],
                    method,
                    method_args.join(", ")
                ))
            }
        }
        FunctionKind::Operator => match name {
            "at" if args.len() == 2 => Some(format!("({})[{}]", args[0], args[1])),
            "first" if args.len() == 1 => Some(format!("({})[0]", args[0])),
            "last" if args.len() == 1 => Some(format!("({})[-1]", args[0])),
            _ => {
                let operator = match name {
                    "add" => "+",
                    "subtract" => "-",
                    "multiply" => "*",
                    "divide" => "/",
                    "mod" => "%",
                    "equal" => "==",
                    "unequal" => "!=",
                    _ => return None,
                };
                if args.len() == 2 {
                    Some(format!("({} {} {})", args[0], operator, args[1]))
                } else {
                    None
                }
            }
        },
    }
}

/// dateAdd/dateSubtract -> `(...) ± 'amount+unit'`.
fn convert_date_arithmetic(args_str: &str, operator: &str) -> Option<String> {
    let args = parse_arguments(args_str);
    if args.len() != 3 {
        return None;
    }
    let date_arg = &args[0];
    // The duration is a literal in the destination, so only a literal
    // amount and unit can go into it.
    let amount = &args[1];
    let is_number = amount.starts_with(|c: char| c.is_ascii_digit())
        && !amount.ends_with('.')
        && amount.parse::<f64>().is_ok();
    let unit = string_literal(&args[2])?;
    if !is_number || unit.is_empty() || !unit.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let unit = match unit {
        "years" => "y",
        "quarters" => "q",
        "months" => "M",
        "weeks" => "w",
        "days" => "d",
        "hours" => "h",
        "minutes" => "m",
        other => other,
    };
    Some(format!("({date_arg}) {operator} '{amount}{unit}'"))
}

/// Replace a whole word, leaving other identifiers alone.
fn replace_word(text: &str, from: &str, to: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < text.len() {
        let boundary_start =
            i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if boundary_start && text[i..].starts_with(from) {
            let end = i + from.len();
            let boundary_end =
                end == text.len() || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
            if boundary_end {
                out.push_str(to);
                i = end;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The next `name(` outside a string literal at or after `from` (itself
/// outside one): its byte position and name; the parenthesis follows the
/// name. Identifiers preceded by a word character or a dot are method
/// calls, not free functions.
fn next_call(formula: &str, from: usize) -> Option<(usize, &str)> {
    let bytes = formula.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut string_char = None;
    for (i, &b) in bytes.iter().enumerate().skip(from) {
        if let Some(quote) = string_char {
            if b == quote && !prev_is_escape(bytes, i) {
                string_char = None;
            }
            continue;
        }
        match b {
            b'"' | b'\'' => string_char = Some(b),
            b'(' => {
                let mut start = i;
                while start > 0 && is_word(bytes[start - 1]) {
                    start -= 1;
                }
                let is_method = start > 0 && bytes[start - 1] == b'.';
                if start < i && !bytes[start].is_ascii_digit() && !is_method {
                    return Some((start, &formula[start..i]));
                }
            }
            _ => {}
        }
    }
    None
}

fn prev_is_escape(bytes: &[u8], at: usize) -> bool {
    at > 0 && bytes[at - 1] == b'\\'
}

/// Byte index of the `)` matching the `(` at `open_pos`, or `None` when
/// unbalanced. String literals are skipped.
fn find_matching_paren(text: &str, open_pos: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut depth = 1i32;
    let mut in_string = false;
    let mut string_char = ' ';
    let mut i = open_pos + 1;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap();
        if in_string {
            if ch == string_char && !prev_is_escape(bytes, i) {
                in_string = false;
            }
        } else {
            match ch {
                '"' | '\'' => {
                    in_string = true;
                    string_char = ch;
                }
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += ch.len_utf8();
    }
    None
}

/// Split an argument list on top-level commas (commas inside nested
/// calls, brackets, or string literals belong to those).
fn parse_arguments(args_str: &str) -> Vec<String> {
    if args_str.trim().is_empty() {
        return Vec::new();
    }
    let mut args = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut in_string = false;
    let mut string_char = ' ';
    let bytes = args_str.as_bytes();
    for (i, ch) in args_str.char_indices() {
        if in_string {
            current.push(ch);
            if ch == string_char && !prev_is_escape(bytes, i) {
                in_string = false;
            }
            continue;
        }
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
    if !current.trim().is_empty() {
        args.push(current.trim().to_string());
    }
    args
}

/// Rollup config -> destination formula, approximating Notion's
/// aggregation over the relation's target property. `None` when the
/// function or its inputs have no equivalent.
pub fn rollup_to_formula(rollup: &Json) -> Option<String> {
    if rollup.is_null() {
        return None;
    }
    let relation_key = rollup
        .get("relation_property_name")
        .or_else(|| rollup.get("relation_property_key"))
        .and_then(Json::as_str)?;
    let rollup_key = rollup
        .get("rollup_property_name")
        .or_else(|| rollup.get("rollup_property_key"))
        .and_then(Json::as_str);
    let function = rollup.get("function").and_then(Json::as_str)?;

    let relation = format!("note[\"{relation_key}\"]");
    let mapped = |key: &str| format!("{relation}.map(value.asFile().properties[\"{key}\"])");

    let formula: String = match function {
        "show_original" => match rollup_key {
            Some(key) => mapped(key),
            None => relation.clone(),
        },
        "show_unique" => match rollup_key {
            Some(key) => format!("{}.flat().unique()", mapped(key)),
            None => format!("{relation}.unique()"),
        },
        "count" => format!("{relation}.length"),
        "count_values" => match rollup_key {
            Some(key) => format!("{}.flat().length", mapped(key)),
            None => format!("{relation}.length"),
        },
        "unique" => match rollup_key {
            Some(key) => format!("{}.flat().unique().length", mapped(key)),
            None => format!("{relation}.unique().length"),
        },
        "empty" => match rollup_key {
            Some(key) => format!(
                "{relation}.filter(value.asFile().properties[\"{key}\"] == null || value.asFile().properties[\"{key}\"] == \"\" || (typeof value.asFile().properties[\"{key}\"] == \"object\" && value.asFile().properties[\"{key}\"].length == 0)).length",
                relation = relation
            ),
            None => format!("if({relation}.length == 0, 1, 0)"),
        },
        "not_empty" => match rollup_key {
            Some(key) => format!(
                "{relation}.filter(value.asFile().properties[\"{key}\"] != null && value.asFile().properties[\"{key}\"] != \"\" && !(typeof value.asFile().properties[\"{key}\"] == \"object\" && value.asFile().properties[\"{key}\"].length == 0)).length",
                relation = relation
            ),
            None => format!("if({relation}.length > 0, 1, 0)"),
        },
        "percent_empty" => match rollup_key {
            Some(key) => {
                let total = format!("{relation}.length");
                let empty = format!(
                    "{relation}.filter(value.asFile().properties[\"{key}\"] == null || value.asFile().properties[\"{key}\"] == \"\" || (typeof value.asFile().properties[\"{key}\"] == \"object\" && value.asFile().properties[\"{key}\"].length == 0)).length"
                );
                format!("if({total} == 0, 0, ({empty} / {total}) * 100)")
            }
            None => format!("if({relation}.length == 0, 100, 0)"),
        },
        "percent_not_empty" => match rollup_key {
            Some(key) => {
                let total = format!("{relation}.length");
                let not_empty = format!(
                    "{relation}.filter(value.asFile().properties[\"{key}\"] != null && value.asFile().properties[\"{key}\"] != \"\" && !(typeof value.asFile().properties[\"{key}\"] == \"object\" && value.asFile().properties[\"{key}\"].length == 0)).length"
                );
                format!("if({total} == 0, 0, ({not_empty} / {total}) * 100)")
            }
            None => format!("if({relation}.length > 0, 100, 0)"),
        },
        "earliest_date" => {
            let key = rollup_key?;
            format!("{}.filter(value != null).map(date(value)).sort()[0]", mapped(key))
        }
        "latest_date" => {
            let key = rollup_key?;
            format!("{}.filter(value != null).map(date(value)).sort()[-1]", mapped(key))
        }
        "date_range" => {
            let key = rollup_key?;
            let dates = format!(
                "{mapped}.filter(value != null).map(date(value)).sort()",
                mapped = mapped(key)
            );
            format!(
                "({dates}[0]).format(\"YYYY-MM-DD\") + \" → \" + ({dates}[-1]).format(\"YYYY-MM-DD\")",
                dates = dates
            )
        }
        _ => return None,
    };
    Some(formula)
}

/// Convenience: conversion gate combining `can_convert` with schema-aware
/// property resolution for hybrid strategy decisions.
pub fn convertible_with_schema(formula: &Json, properties: &Json) -> bool {
    let Some(expression) = formula_expression(formula) else {
        return false;
    };
    let resolved = resolve_property_placeholders(expression, properties);
    can_convert(&resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parse_arguments_splits_top_level_commas() {
        let args = parse_arguments("\"a, b\", f(1, 2), [3, 4]");
        assert_eq!(args, vec!["\"a, b\"", "f(1, 2)", "[3, 4]"]);
        assert!(parse_arguments("  ").is_empty());
    }

    #[test]
    fn converts_prop_and_operators() {
        let out = convert("prop(\"Done\") == true", None).unwrap();
        assert_eq!(out, "note[\"Done\"] == true");

        let out = convert("add(1, 2)", None).unwrap();
        assert_eq!(out, "(1 + 2)");
    }

    #[test]
    fn converts_methods_and_aggregations() {
        let out = convert("contains(prop(\"Tags\"), \"x\")", None).unwrap();
        assert_eq!(out, "(note[\"Tags\"]).contains(\"x\")");

        let out = convert("sum(1, 2, 3)", None).unwrap();
        assert_eq!(out, "[1, 2, 3].flat().sum()");
    }

    #[test]
    fn converts_length_format_and_tonumber() {
        let out = convert("format(toNumber(prop(\"N\")))", None).unwrap();
        assert_eq!(out, "(number(note[\"N\"])).toString()");
        let out = convert("length(prop(\"T\"))", None).unwrap();
        assert_eq!(out, "(note[\"T\"]).length");
    }

    #[test]
    fn parse_date_becomes_date_day() {
        let out = convert("year(parseDate(\"2024-11-03\"))", None).unwrap();
        assert_eq!(out, "(date(\"2024-11-03\")).year");
    }

    #[test]
    fn date_arithmetic_converts() {
        let out = convert("dateAdd(now(), 1, \"days\")", None).unwrap();
        assert_eq!(out, "(now()) + '1d'");
        let out = convert("dateSubtract(now(), 2, \"months\")", None).unwrap();
        assert_eq!(out, "(now()) - '2M'");
    }

    #[test]
    fn test_function_becomes_matches() {
        let out = convert("test(prop(\"T\"), \"^\")", None).unwrap();
        assert_eq!(out, "/^/.matches(note[\"T\"])");
    }

    #[test]
    fn unsupported_functions_block_conversion() {
        assert!(convert("sqrt(4)", None).is_none());
        assert!(convert("mysteryFn(1)", None).is_none());
        assert!(can_convert("prop(\"A\")"));
    }

    #[test]
    fn property_id_placeholders_resolve() {
        let schema = json!({
            "Y%3Ecd": { "id": "Y%3Ecd", "name": "Year", "type": "number" }
        });
        let out = convert(
            "{{notion:block_property:Y%3Ecd:11111111:2222}} + 1",
            Some(&schema),
        )
        .unwrap();
        assert_eq!(out, "note[\"Year\"] + 1");
    }

    #[test]
    fn map_filter_rename_current_to_value() {
        let out = convert("map(prop(\"L\"), current + 1)", None).unwrap();
        assert_eq!(out, "(note[\"L\"]).map(value + 1)");
    }

    #[test]
    fn rollup_functions_map_to_formulas() {
        let rollup = json!({
            "relation_property_name": "Sequel",
            "rollup_property_name": "Year",
            "function": "show_original"
        });
        assert_eq!(
            rollup_to_formula(&rollup).unwrap(),
            "note[\"Sequel\"].map(value.asFile().properties[\"Year\"])"
        );
        let count = json!({
            "relation_property_name": "Sequel",
            "function": "count"
        });
        assert_eq!(
            rollup_to_formula(&count).unwrap(),
            "note[\"Sequel\"].length"
        );
        assert!(rollup_to_formula(&json!({"function": "unknown"})).is_none());
    }

    #[test]
    fn string_literals_are_not_scanned() {
        // A function-shaped string literal must not disqualify conversion.
        let out = convert("if(prop(\"A\"), \"sqrt(4)\", \"\")", None).unwrap();
        assert_eq!(out, "if(note[\"A\"], \"sqrt(4)\", \"\")");
    }

    #[test]
    fn word_replacement_respects_boundaries() {
        assert_eq!(
            replace_word("current + currently", "current", "value"),
            "value + currently"
        );
    }

    #[test]
    fn nested_calls_convert_innermost_first() {
        let out = convert("format(abs(prop(\"N\")))", None).unwrap();
        assert_eq!(out, "((note[\"N\"]).abs()).toString()");
    }

    #[test]
    fn formula_expression_reader() {
        let config = json!({ "expression": "prop(\"A\")" });
        assert_eq!(formula_expression(&config), Some("prop(\"A\")"));
        assert_eq!(formula_expression(&json!({})), None);
    }

    /// Every formula here used to convert to a column that is an error in
    /// the base; `None` keeps the value Notion computed.
    #[test]
    fn notion_only_syntax_keeps_the_stored_value() {
        for formula in [
            "dateAdd(prop(\"Start\"), prop(\"Days\"), \"days\")",
            "dateSubtract(now(), 1, prop(\"Unit\"))",
            "prop(\"Due\").formatDate(\"MMM D\")",
            "prop(\"Title\").replaceAll(\"a\", \"b\")",
            "prop(\"L\").map(current + 1)",
            "prop(\"A\") and not prop(\"B\")",
            "prop(\"A\") or prop(\"B\")",
            "prop(\"Done\") ? \"yes\" : \"no\"",
            "prop(\"N\") ^ 2",
            "/* note */ prop(\"N\") + 1",
            "test(prop(\"T\"), prop(\"Pattern\"))",
            "add(1, 2, 3)",
            "parseDate(format(prop(\"T\")))",
        ] {
            assert_eq!(convert(formula, None), None, "{formula}");
        }
        // The same words and marks inside text are only text.
        let out = convert("if(prop(\"A and B\"), \"yes? not {x}\", \"\")", None).unwrap();
        assert_eq!(out, "if(note[\"A and B\"], \"yes? not {x}\", \"\")");
        let out = convert("prop(\"T\").lower().contains(\"x\")", None).unwrap();
        assert_eq!(out, "note[\"T\"].lower().contains(\"x\")");
    }

    #[test]
    fn regex_text_is_escaped_and_not_rewritten() {
        let out = convert("test(prop(\"T\"), \"https://x\\/y\")", None).unwrap();
        assert_eq!(out, "/https:\\/\\/x\\/y/.matches(note[\"T\"])");
        let out = convert("test(prop(\"T\"), \"add(1,2)|'\")", None).unwrap();
        assert_eq!(out, "/add(1,2)|'/.matches(note[\"T\"])");
    }

    #[test]
    fn long_formulas_convert_completely() {
        let calls = |n: usize| {
            let parts: Vec<String> = (0..n).map(|i| format!("format(prop(\"P{i}\"))")).collect();
            parts.join(" + ")
        };
        let out = convert(&calls(25), None).unwrap();
        assert!(!out.contains("format("), "{out}");
        assert_eq!(out.matches(".toString()").count(), 25);
    }

    #[test]
    fn a_formula_at_the_size_cap_converts_quickly() {
        // `if(` calls are skipped and `add(` calls rewritten, nested, so any
        // rescan per call multiplies them.
        let depth = 540;
        let formula = format!(
            "{}{}1{}{}",
            "if(".repeat(depth),
            "add(1,".repeat(depth),
            ")".repeat(depth),
            ",1,1)".repeat(depth)
        );
        assert!((MAX_FORMULA_LEN * 9 / 10..=MAX_FORMULA_LEN).contains(&formula.len()));
        let started = std::time::Instant::now();
        let out = convert(&formula, None).unwrap();
        assert!(!out.contains("add("));
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}
