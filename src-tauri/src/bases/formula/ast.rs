//! Typed value + expression-tree types shared by [`super::parse`] (builds
//! [`Expr`]) and [`super::eval`] (walks it, producing [`Value`]s).

use crate::bases::BaseParseError;

/// A typed value the evaluator produces/consumes. Deliberately small: this
/// is not Obsidian's full wrapper hierarchy (`gW`/`CW`/`EW`/`LW`/… from the
/// deep-dive card), just enough shapes (`Null`/`Bool`/`Number`/`Str`/`List`)
/// to evaluate the expression subset this module supports.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    List(Vec<Value>),
}

impl Value {
    /// Matches the deep-dive card's `isTruthy` table: string non-empty,
    /// number non-zero, list non-empty, null/false always falsy.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0,
            Value::Str(s) => !s.is_empty(),
            Value::List(l) => !l.is_empty(),
        }
    }

    pub(super) fn display_string(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::Bool(b) => b.to_string(),
            Value::Number(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    n.to_string()
                }
            }
            Value::Str(s) => s.clone(),
            Value::List(items) => items
                .iter()
                .map(Value::display_string)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    pub(super) fn as_number(&self) -> Result<f64, BaseParseError> {
        match self {
            Value::Number(n) => Ok(*n),
            Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
            Value::Str(s) => s
                .trim()
                .parse()
                .map_err(|_| BaseParseError::Formula(format!("'{s}' is not a number"))),
            other => Err(BaseParseError::Formula(format!(
                "{other:?} cannot be used as a number"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UnOp {
    Not,
    Neg,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

/// A parsed formula expression tree.
#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Null,
    Bool(bool),
    Number(f64),
    Str(String),
    List(Vec<Expr>),
    Ident(String),
    /// `<expr>.<field>` with no call parens — a namespace property read.
    Property(Box<Expr>, String),
    /// `<expr>.<method>(<args>)`.
    MethodCall(Box<Expr>, String, Vec<Expr>),
    /// `<name>(<args>)` — a global function.
    FnCall(String, Vec<Expr>),
    /// `<expr>[<expr>]`.
    Index(Box<Expr>, Box<Expr>),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
}
