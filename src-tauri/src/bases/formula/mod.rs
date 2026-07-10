//! Formula AST parser + typed value evaluator — the `NK`/`DK` engine from
//! the deep-dive card (`EH-0028-sub-card-bases-formula-function-semantics-...md`).
//! This is deliberately a subset: arithmetic (`+ - * / %`), comparisons
//! (`== != < <= > >=`), logical (`&& ||`, `!`), string/number/list literals,
//! `note.*`/`file.*`/`formula.*`/`this.*` namespace property access, a
//! handful of type methods (the ones the deep-dive card's evidence table
//! names: `contains`/`isEmpty`/`round`/`toFixed`/…), and a handful of
//! globals (`if`/`min`/`max`/`list`/`number`). The full global set
//! (`now`/`today`/`date`/`random`/`link`/`duration`/`image`/`icon`/`file`/
//! `html`/`escapeHTML`) and `file.*` implicit properties (name/path/ctime/…)
//! need vault/clock access this evaluator isn't wired to yet — follow-on
//! scope, surfaced as a [`super::BaseParseError::Formula`], never silently
//! wrong.
//!
//! Cycle detection + memoization (`get_formula_value`) mirrors the deep-dive
//! card's `aY.getFormulaValue` pseudo code: a sentinel is written into the
//! cache BEFORE evaluating a named formula, so a formula that (directly or
//! transitively) references itself hits the sentinel and returns an error
//! instead of recursing forever.
//!
//! Split into three submodules (single-file version exceeded this repo's
//! ~400-line-per-file guideline, same reason `bases.rs` itself was split
//! into `bases/mod.rs` + `filter.rs` + `regex_lite.rs` in an earlier bite):
//! [`ast`] (the [`Value`]/[`Expr`] types), [`parse`] (lexer + recursive-
//! descent parser), [`eval`] ([`FormulaContext`] + the tree-walking
//! evaluator). Tests live in a fourth `tests` submodule since they exercise
//! parse+eval together.

mod ast;
mod eval;
mod parse;
#[cfg(test)]
mod tests;

pub use ast::{BinOp, Expr, UnOp, Value};
pub use eval::{eval_formula, FormulaContext};
pub use parse::parse_formula;
