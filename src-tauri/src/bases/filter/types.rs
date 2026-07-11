use crate::bases::regex_lite;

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
