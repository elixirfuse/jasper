//! Bases (`.base`) database view schema parsing — TODO.md §14 first slice.
//!
//! `.base` files are YAML documents (Obsidian's Bases feature; see
//! `reference/feature-map/cards/EH-0026-deep-dive-bases-base-database-views.md`
//! for the reverse-engineered schema this module implements). Rather than add
//! a YAML crate dependency (`serde_yaml`/`yaml-rust2` were the candidates —
//! an ask-first decision per this repo's dependency policy, and neither is
//! already a transitive dependency), this module hand-rolls a parser for the
//! small YAML subset `.base` files actually use: block mappings, block
//! sequences (`- `), and scalars, all indentation-delimited. Same precedent
//! as [`crate::parse::extract::extract_frontmatter`] (frontmatter is
//! technically YAML too, and is hand-rolled there for the same
//! "avoid unnecessary dependencies" reason). Flow style (`{a: b}`, `[1, 2]`)
//! and multi-line block scalars (`|`, `>`) are NOT supported — every `.base`
//! example in the deep-dive card uses block style throughout; if real-world
//! files need flow style, that is follow-on work, not a silent data loss (an
//! unparseable line becomes a [`BaseParseError`], never a swallowed value).

/// Filter operator registry (empty/contains/matches/date-bound) evaluated
/// over frontmatter, plus the `base:query` command support code.
pub mod filter;
/// Formula AST parser + typed value evaluator (arithmetic, comparisons, a
/// handful of type methods/globals, `formula.*` cycle detection).
pub mod formula;
/// Surgical single-key frontmatter set/remove (Kanban card moves).
pub mod frontmatter_set;
/// Hand-rolled regex subset used by the `matches` filter operator — no
/// `regex` crate dependency, same "avoid unnecessary dependencies"
/// precedent as this module's hand-rolled YAML parser.
pub(crate) mod regex_lite;

mod property;
mod schema;
mod yaml;

pub use property::{resolve_property_value, SortKey};
pub use schema::{parse_base, BaseSchema, BaseView, FilterNode, GroupBy, SortSpec};
pub use yaml::{unquote, Yaml};

/// Error parsing a `.base` file's YAML or mapping it onto the schema.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BaseParseError {
    #[error("line {line}: inconsistent indentation")]
    BadIndent { line: usize },
    #[error("line {line}: expected 'key: value' or a list item")]
    Malformed { line: usize },
    #[error("schema: {0}")]
    Schema(String),
    #[error("filter: {0}")]
    Filter(String),
    #[error("formula: {0}")]
    Formula(String),
}

/// Maximum block-nesting / filter-combinator depth. `.base` files are
/// untrusted input (a vault is often a synced folder), and the parser is
/// recursive per indentation level (`parse_lines`/`parse_map`/`parse_seq`/
/// `parse_scalar_or_nested`) and per nested `and`/`or`/`not`
/// (`parse_filter_node`). A deeply nested document would otherwise recurse
/// until the stack overflows (an unrecoverable abort). Past this cap the
/// parser returns a [`BaseParseError`] instead of recursing further.
pub(crate) const MAX_NESTING_DEPTH: usize = 128;
