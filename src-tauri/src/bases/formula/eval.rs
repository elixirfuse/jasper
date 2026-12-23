//! Tree-walking evaluator: [`Expr`] + [`FormulaContext`] -> [`Value`].
//! [`FormulaContext::get_formula_value`] is the memoized/cycle-detecting
//! entry point for `formula.<name>` lookups (deep-dive card's
//! `aY.getFormulaValue`); [`eval_formula`] is the plain parse+eval helper
//! for a one-off expression string (a filter leaf, a summary expression).

use std::cell::RefCell;
use std::collections::HashMap;

use crate::bases::BaseParseError;
use crate::unicode_fold::fold_marks;

use super::ast::{BinOp, Expr, UnOp, Value};
use super::parse::parse_formula;

/// Mirrors [`super::parse::MAX_NESTING_DEPTH`] — the evaluator walks the
/// AST recursively, so a deeply-nested expression (e.g. 100k `!`/`(` chains)
/// would also stack-overflow without a cap.
const MAX_NESTING_DEPTH: usize = 128;

/// Maximum precision for the `toFixed` method — an attacker-controlled
/// `.base` formula could request `toFixed(999999)` and allocate ~1 GB.
const MAX_TOFIXED_DIGITS: usize = 100;

/// Maximum digit count for the `round` method. `10f64.powi(digits)` overflows
/// to inf past a small bound, and inf/inf is NaN; f64 carries ~15-17
/// significant digits, so 15 is the meaningful ceiling.
const MAX_ROUND_DIGITS: i32 = 15;

/// Largest value (string bytes plus list items, see [`value_size`]) a formula
/// may build. Memoized `formula.f + formula.f` doubles a value per formula,
/// so without a cap 40 formulas ask for terabytes and abort the process. The
/// depth cap and token cap bound the tree, not the size of what it builds.
const MAX_VALUE_SIZE: usize = 1 << 20;

enum CacheSlot {
    /// Sentinel written before evaluating a named formula — a re-entrant
    /// lookup of the same name (directly or transitively) hits this and
    /// errors instead of recursing forever. Mirrors the deep-dive card's
    /// `aY.getFormulaValue`: `cache[name] = rY` (a fresh `Symbol()`) written
    /// BEFORE `formulas[name].getValue(ctx)` runs.
    InProgress,
    Done(Value),
}

/// Per-query evaluation context: one file's frontmatter + the schema's
/// named `formulas` map, plus the memoization cache `formula.*` lookups
/// share across an evaluation.
pub struct FormulaContext<'a> {
    pub frontmatter: &'a HashMap<String, String>,
    pub formulas: &'a HashMap<String, String>,
    cache: RefCell<HashMap<String, CacheSlot>>,
}

impl<'a> FormulaContext<'a> {
    /// Creates a new `FormulaContext` with the given frontmatter properties and named formulas.
    pub fn new(
        frontmatter: &'a HashMap<String, String>,
        formulas: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            frontmatter,
            formulas,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// Resolve `formula.<name>`: parse + evaluate `formulas[name]` once,
    /// memoizing the result; a formula that references itself (directly or
    /// through a chain of other formulas) is a [`BaseParseError::Formula`],
    /// never an infinite loop. An undefined formula name resolves to
    /// [`Value::Null`] (matches `oY.getByIdentifier`'s fallback: an unknown
    /// identifier is a missing property, not a hard error).
    pub fn get_formula_value(&self, name: &str) -> Result<Value, BaseParseError> {
        self.formula_value_at(name, 0)
    }

    /// [`Self::get_formula_value`] reached from inside another expression at
    /// `depth`. The referenced formula continues that depth instead of
    /// starting at 0: a chain `f0: formula.f1`, `f1: formula.f2`, ... would
    /// otherwise get a fresh [`MAX_NESTING_DEPTH`] per link and overflow the
    /// stack.
    fn formula_value_at(&self, name: &str, depth: usize) -> Result<Value, BaseParseError> {
        if let Some(slot) = self.cache.borrow().get(name) {
            return match slot {
                CacheSlot::InProgress => Err(BaseParseError::Formula(format!(
                    "formula '{name}' has a circular reference (it depends on itself, directly or through other formulas)"
                ))),
                CacheSlot::Done(v) => Ok(v.clone()),
            };
        }
        let Some(text) = self.formulas.get(name) else {
            return Ok(Value::Null);
        };
        self.cache
            .borrow_mut()
            .insert(name.to_string(), CacheSlot::InProgress);
        match parse_formula(text).and_then(|expr| eval_expr_depth(&expr, self, depth)) {
            Ok(v) => {
                self.cache
                    .borrow_mut()
                    .insert(name.to_string(), CacheSlot::Done(v.clone()));
                Ok(v)
            }
            Err(e) => {
                // Clear the sentinel rather than leave it: a caller
                // evaluating a *different* row/context with the same
                // formula name should get a fresh attempt, not a stale
                // "circular reference" for what was really a parse/eval
                // error the first time.
                self.cache.borrow_mut().remove(name);
                Err(e)
            }
        }
    }
}

/// Parse and evaluate a formula expression string against `ctx`.
pub fn eval_formula(text: &str, ctx: &FormulaContext) -> Result<Value, BaseParseError> {
    let expr = parse_formula(text)?;
    eval_expr(&expr, ctx)
}

/// Most significant digits an f64 carries unchanged. Longer digit runs are
/// ids, not quantities, and would come back altered.
const MAX_PLAIN_DIGITS: usize = 15;

/// `text` as a number if it is written as a plain decimal (`5`, `-2`,
/// `10.50`). Stricter than `parse::<f64>()`, which also takes `inf`, `nan`,
/// `1e5` and `+1555...`, and turns `007` into 7: those stay text, because
/// showing the value again would change what the note says.
fn plain_number(text: &str) -> Option<f64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (int, frac) = digits.split_once('.').unwrap_or((digits, "0"));
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(int) || !all_digits(frac) || (int.len() > 1 && int.starts_with('0')) {
        return None;
    }
    if digits.bytes().filter(u8::is_ascii_digit).count() > MAX_PLAIN_DIGITS {
        return None;
    }
    text.parse().ok()
}

/// Frontmatter is stored as text; give numbers and booleans back their type,
/// or `rating > 5` compares `"10"` with `"5"` and `if(done, ...)` takes the
/// text `"false"` for true.
fn frontmatter_value(ctx: &FormulaContext, field: &str) -> Value {
    match ctx.frontmatter.get(field).map(String::as_str) {
        Some("true") => Value::Bool(true),
        Some("false") => Value::Bool(false),
        Some(v) => plain_number(v).map_or_else(|| Value::Str(v.to_string()), Value::Number),
        None => Value::Null,
    }
}

fn resolve_ident(name: &str, ctx: &FormulaContext) -> Result<Value, BaseParseError> {
    match name {
        // A bare namespace name with no property access isn't itself a
        // usable value; `note.x`/`file.x`/`formula.x`/`this.x` (handled in
        // `eval_property`) are the real accessors.
        "note" | "file" | "formula" | "this" => Ok(Value::Null),
        // Bare identifier == implicit `note.<name>` (case-sensitive; the
        // deep-dive card's `note.getInsensitive` case-folding is a
        // follow-on refinement — filter.rs's property lookup is likewise
        // case-sensitive today).
        _ => Ok(frontmatter_value(ctx, name)),
    }
}

fn eval_property(
    base: &Expr,
    field: &str,
    ctx: &FormulaContext,
    depth: usize,
) -> Result<Value, BaseParseError> {
    if let Expr::Ident(name) = base {
        match name.as_str() {
            "note" | "this" => return Ok(frontmatter_value(ctx, field)),
            "formula" => return ctx.formula_value_at(field, depth),
            // `file.*` implicit properties (name/path/ctime/mtime/tags/…)
            // need vault metadata this evaluator has no handle to yet.
            "file" => return Ok(Value::Null),
            _ => {}
        }
    }
    Err(BaseParseError::Formula(format!(
        "property access '.{field}' is only supported on note./file./formula./this identifiers"
    )))
}

fn arg_str(args: &[Value], i: usize) -> Result<String, BaseParseError> {
    args.get(i)
        .map(Value::display_string)
        .ok_or_else(|| BaseParseError::Formula(format!("method call missing argument {i}")))
}

fn arg_num(args: &[Value], i: usize) -> Result<f64, BaseParseError> {
    args.get(i)
        .ok_or_else(|| BaseParseError::Formula(format!("method call missing argument {i}")))?
        .as_number()
}

/// Type methods this evaluator supports — the subset the deep-dive card's
/// evidence table (EH-0028) names with observed semantics. An unrecognized
/// `(type, method)` pair is a [`BaseParseError::Formula`], never a silent
/// no-op.
fn call_method(base: &Value, method: &str, args: &[Value]) -> Result<Value, BaseParseError> {
    match (base, method) {
        (Value::Str(s), "isEmpty") => Ok(Value::Bool(s.is_empty())),
        (Value::Str(s), "contains") => {
            let needle = arg_str(args, 0)?;
            // Case-SENSITIVE but accent-insensitive substring match, consistent
            // with the filter-leaf `Contains` operator (filter/eval.rs).
            Ok(Value::Bool(
                !needle.is_empty() && fold_marks(s).contains(fold_marks(&needle).as_str()),
            ))
        }
        (Value::Str(s), "startsWith") => Ok(Value::Bool(
            fold_marks(s).starts_with(fold_marks(&arg_str(args, 0)?).as_str()),
        )),
        (Value::Str(s), "endsWith") => Ok(Value::Bool(
            fold_marks(s).ends_with(fold_marks(&arg_str(args, 0)?).as_str()),
        )),
        (Value::Str(s), "lower") => Ok(Value::Str(s.to_lowercase())),
        (Value::Str(s), "upper") => Ok(Value::Str(s.to_uppercase())),
        (Value::List(items), "isEmpty") => Ok(Value::Bool(items.is_empty())),
        (Value::List(items), "contains") => {
            let needle = args.first().cloned().unwrap_or(Value::Null);
            Ok(Value::Bool(items.iter().any(|i| {
                *i == needle || (is_typed_text_pair(i, &needle) && loose_eq(i, &needle))
            })))
        }
        (Value::Number(n), "round") => {
            let raw = if args.is_empty() {
                0.0
            } else {
                arg_num(args, 0)?
            };
            // Cap the digit count: `10f64.powi(digits)` overflows to inf past
            // a small bound, and inf/inf is NaN. f64 carries ~15-17
            // significant digits, so 15 is the meaningful ceiling.
            let digits = (raw as i32).min(MAX_ROUND_DIGITS);
            let factor = 10f64.powi(digits);
            Ok(Value::Number((n * factor).round() / factor))
        }
        (Value::Number(n), "toFixed") => {
            let raw = arg_num(args, 0)?;
            if raw < 0.0 {
                return Err(BaseParseError::Formula(
                    "toFixed precision must be non-negative".to_string(),
                ));
            }
            let digits = (raw as usize).min(MAX_TOFIXED_DIGITS);
            Ok(Value::Str(format!("{n:.digits$}")))
        }
        (Value::Null, "isEmpty") => Ok(Value::Bool(true)),
        (Value::Number(_) | Value::Bool(_), "isEmpty") => Ok(Value::Bool(false)),
        // A frontmatter `zip: 90210` is a number here, but its author may
        // well treat it as text.
        (
            Value::Number(_) | Value::Bool(_),
            "contains" | "startsWith" | "endsWith" | "lower" | "upper",
        ) => call_method(&Value::Str(base.display_string()), method, args),
        _ => Err(BaseParseError::Formula(format!(
            "unsupported method '{method}' for this value type"
        ))),
    }
}

/// Global functions this evaluator supports (`if`/`min`/`max`/`list`/
/// `number`) — the pure, context-free subset of the deep-dive card's
/// global-function list. `now`/`today`/`date`/`random`/`link`/`duration`/
/// `image`/`icon`/`file`/`html`/`escapeHTML` need clock/vault/render access
/// this evaluator isn't wired to and are follow-on scope.
fn call_global(name: &str, args: &[Value]) -> Result<Value, BaseParseError> {
    match name {
        "if" => {
            if args.len() != 3 {
                return Err(BaseParseError::Formula(
                    "if() takes exactly 3 arguments (condition, then, else)".to_string(),
                ));
            }
            Ok(if args[0].is_truthy() {
                args[1].clone()
            } else {
                args[2].clone()
            })
        }
        "min" | "max" => {
            if args.is_empty() {
                return Err(BaseParseError::Formula(format!(
                    "{name}() needs at least one argument"
                )));
            }
            let mut nums = args.iter().map(Value::as_number);
            let mut best = nums.next().expect("checked non-empty above")?;
            for n in nums {
                let n = n?;
                if (name == "min" && n < best) || (name == "max" && n > best) {
                    best = n;
                }
            }
            Ok(Value::Number(best))
        }
        "list" => Ok(Value::List(args.to_vec())),
        "number" => {
            let v = args.first().ok_or_else(|| {
                BaseParseError::Formula("number() needs one argument".to_string())
            })?;
            Ok(Value::Number(v.as_number()?))
        }
        other => Err(BaseParseError::Formula(format!(
            "unsupported global function '{other}' (now/today/date/random/link/duration/image/icon/file/html/escapeHTML are follow-on scope)"
        ))),
    }
}

fn index_value(base: &Value, idx: &Value) -> Result<Value, BaseParseError> {
    match base {
        Value::List(items) => {
            let n = idx.as_number()?;
            // A non-finite index (NaN/inf) is out of range -> Null, NOT
            // items[0]: `NaN as i64` saturates to 0, which would silently
            // return the first element.
            if !n.is_finite() {
                return Ok(Value::Null);
            }
            let i = n as i64;
            if i < 0 || i as usize >= items.len() {
                return Ok(Value::Null);
            }
            Ok(items[i as usize].clone())
        }
        _ => Err(BaseParseError::Formula(
            "index access '[...]' is only supported on lists".to_string(),
        )),
    }
}

/// A number or boolean on one side and text on the other: `rating` (10 in the
/// frontmatter) against a quoted `"10"`.
fn is_typed_text_pair(a: &Value, b: &Value) -> bool {
    matches!(
        (a, b),
        (Value::Number(_) | Value::Bool(_), Value::Str(_))
            | (Value::Str(_), Value::Number(_) | Value::Bool(_))
    )
}

/// Loose equality: exact match first, else fall back to comparing display
/// strings (so `1 == "1"` and `true == "true"` behave like the deep-dive
/// card's `gW.looseEquals` cross-type fallback, without pulling in the full
/// per-type-pair table).
fn loose_eq(a: &Value, b: &Value) -> bool {
    if a == b || a.display_string() == b.display_string() {
        return true;
    }
    // Two strings also compare accent-insensitively (case still matters);
    // numbers/bools/dates/lists keep exact semantics.
    match (a, b) {
        (Value::Str(x), Value::Str(y)) => fold_marks(x) == fold_marks(y),
        // `version: 1.10` is the number 1.1 but must still equal "1.10".
        (Value::Number(n), Value::Str(s)) | (Value::Str(s), Value::Number(n)) => {
            plain_number(s) == Some(*n)
        }
        _ => false,
    }
}

fn compare(a: &Value, b: &Value) -> Result<std::cmp::Ordering, BaseParseError> {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x
            .partial_cmp(y)
            .ok_or_else(|| BaseParseError::Formula("cannot compare NaN".to_string())),
        _ => Ok(a.display_string().cmp(&b.display_string())),
    }
}

fn eval_binary_depth(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    ctx: &FormulaContext,
    depth: usize,
) -> Result<Value, BaseParseError> {
    // `&&`/`||` short-circuit: the right side is only evaluated when needed.
    if op == BinOp::And {
        return Ok(Value::Bool(
            eval_expr_depth(lhs, ctx, depth)?.is_truthy()
                && eval_expr_depth(rhs, ctx, depth)?.is_truthy(),
        ));
    }
    if op == BinOp::Or {
        return Ok(Value::Bool(
            eval_expr_depth(lhs, ctx, depth)?.is_truthy()
                || eval_expr_depth(rhs, ctx, depth)?.is_truthy(),
        ));
    }
    let l = eval_expr_depth(lhs, ctx, depth)?;
    let r = eval_expr_depth(rhs, ctx, depth)?;
    Ok(match op {
        BinOp::Add => {
            if let (Value::Number(a), Value::Number(b)) = (&l, &r) {
                Value::Number(a + b)
            } else {
                // "typed" per the deep-dive card's arithmetic table: `+` on
                // anything involving a non-number is string concatenation.
                let (l, r) = (l.display_string(), r.display_string());
                check_size(l.len().saturating_add(r.len()))?;
                Value::Str(l + &r)
            }
        }
        BinOp::Sub => Value::Number(l.as_number()? - r.as_number()?),
        BinOp::Mul => Value::Number(l.as_number()? * r.as_number()?),
        BinOp::Div => {
            let denom = r.as_number()?;
            if denom == 0.0 {
                return Err(BaseParseError::Formula("division by zero".to_string()));
            }
            Value::Number(l.as_number()? / denom)
        }
        BinOp::Mod => {
            let denom = r.as_number()?;
            if denom == 0.0 {
                return Err(BaseParseError::Formula("modulo by zero".to_string()));
            }
            Value::Number(l.as_number()? % denom)
        }
        BinOp::Eq => Value::Bool(loose_eq(&l, &r)),
        BinOp::Ne => Value::Bool(!loose_eq(&l, &r)),
        BinOp::Lt => Value::Bool(compare(&l, &r)? == std::cmp::Ordering::Less),
        BinOp::Le => Value::Bool(compare(&l, &r)? != std::cmp::Ordering::Greater),
        BinOp::Gt => Value::Bool(compare(&l, &r)? == std::cmp::Ordering::Greater),
        BinOp::Ge => Value::Bool(compare(&l, &r)? != std::cmp::Ordering::Less),
        BinOp::And | BinOp::Or => unreachable!("handled above via short-circuit"),
    })
}

fn eval_expr(expr: &Expr, ctx: &FormulaContext) -> Result<Value, BaseParseError> {
    eval_expr_depth(expr, ctx, 0)
}

/// Bytes of string plus one per list item. Recursion is bounded by list
/// nesting, which the shared evaluation depth caps.
fn value_size(v: &Value) -> usize {
    match v {
        Value::Str(s) => s.len(),
        Value::List(items) => items
            .iter()
            .fold(items.len(), |acc, i| acc.saturating_add(value_size(i))),
        _ => 1,
    }
}

fn check_size(size: usize) -> Result<(), BaseParseError> {
    if size > MAX_VALUE_SIZE {
        return Err(BaseParseError::Formula(format!(
            "formula value exceeds the maximum size of {MAX_VALUE_SIZE} bytes"
        )));
    }
    Ok(())
}

/// Evaluate list items or call arguments, refusing once their total size
/// passes [`MAX_VALUE_SIZE`]. Checked per item, so a list of a few thousand
/// references to one large memoized value stops at the cap instead of after
/// cloning every one of them.
fn eval_all(
    exprs: &[Expr],
    ctx: &FormulaContext,
    depth: usize,
) -> Result<Vec<Value>, BaseParseError> {
    let mut out = Vec::with_capacity(exprs.len());
    let mut total = 0usize;
    for e in exprs {
        let v = eval_expr_depth(e, ctx, depth)?;
        total = total.saturating_add(value_size(&v)).saturating_add(1);
        check_size(total)?;
        out.push(v);
    }
    Ok(out)
}

fn eval_expr_depth(
    expr: &Expr,
    ctx: &FormulaContext,
    depth: usize,
) -> Result<Value, BaseParseError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(BaseParseError::Formula(
            "maximum nesting depth exceeded".to_string(),
        ));
    }
    let d = depth + 1;
    match expr {
        Expr::Null => Ok(Value::Null),
        Expr::Bool(b) => Ok(Value::Bool(*b)),
        Expr::Number(n) => Ok(Value::Number(*n)),
        Expr::Str(s) => Ok(Value::Str(s.clone())),
        Expr::List(items) => Ok(Value::List(eval_all(items, ctx, d)?)),
        Expr::Ident(name) => resolve_ident(name, ctx),
        Expr::Property(base, field) => eval_property(base, field, ctx, d),
        Expr::MethodCall(base, method, args) => {
            let base_val = eval_expr_depth(base, ctx, d)?;
            let arg_vals = eval_all(args, ctx, d)?;
            call_method(&base_val, method, &arg_vals)
        }
        Expr::FnCall(name, args) => {
            let arg_vals = eval_all(args, ctx, d)?;
            call_global(name, &arg_vals)
        }
        Expr::Index(base, idx) => {
            let base_val = eval_expr_depth(base, ctx, d)?;
            let idx_val = eval_expr_depth(idx, ctx, d)?;
            index_value(&base_val, &idx_val)
        }
        Expr::Unary(op, inner) => {
            let v = eval_expr_depth(inner, ctx, d)?;
            Ok(match op {
                UnOp::Not => Value::Bool(!v.is_truthy()),
                UnOp::Neg => Value::Number(-v.as_number()?),
            })
        }
        Expr::Binary(op, lhs, rhs) => eval_binary_depth(*op, lhs, rhs, ctx, d),
    }
}
