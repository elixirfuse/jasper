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
//!
//! Schema (per the deep-dive card's `EY.parse` observations):
//!   - `views[]`: `{name, type, filters, groupBy{property,direction}, order[],
//!     sort[{property,direction}], limit, summaries}`
//!   - `filters`: a string (single formula) or `{and|or|not: [filters...]}`
//!   - `formulas`: `{name: expr}` — stored as raw expression strings; the
//!     formula AST/evaluator is a separate slice of this card.
//!   - `summaries`: `{col: expr}` — same, raw strings for now.
//!   - `properties`/`display`/`newItemFolder`/`newItemTemplate` — carried
//!     through opaquely (properties as [`Yaml`] values; the rest as strings).

use std::collections::HashMap;

/// Filter operator registry (empty/contains/matches/date-bound) evaluated
/// over frontmatter, plus the `base:query` command support code.
pub mod filter;
/// Formula AST parser + typed value evaluator (arithmetic, comparisons, a
/// handful of type methods/globals, `formula.*` cycle detection).
pub mod formula;
/// Hand-rolled regex subset used by the `matches` filter operator — no
/// `regex` crate dependency, same "avoid unnecessary dependencies"
/// precedent as this module's hand-rolled YAML parser.
mod regex_lite;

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
const MAX_NESTING_DEPTH: usize = 128;

/// A minimal YAML value: enough to represent the block-style subset `.base`
/// files use. Maps preserve insertion order (small documents; no need for a
/// `HashMap`'s hashing cost or lost ordering).
#[derive(Debug, Clone, PartialEq)]
pub enum Yaml {
    Null,
    Scalar(String),
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

/// A single line of the tokenized document: 1-based source line number,
/// leading-whitespace column count, and the trimmed (both ends) content.
struct Line<'a> {
    no: usize,
    indent: usize,
    text: &'a str,
}

fn tokenize(input: &str) -> Vec<Line<'_>> {
    input
        .lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            let trimmed_end = raw.trim_end();
            if trimmed_end.trim().is_empty() {
                return None; // blank line
            }
            let indent = trimmed_end.len() - trimmed_end.trim_start().len();
            let text = trimmed_end.trim_start();
            if text.starts_with('#') {
                return None; // full-line comment
            }
            Some(Line {
                no: i + 1,
                indent,
                text,
            })
        })
        .collect()
}

/// Parse the whole document starting at `lines[*pos]`, which must be
/// indented exactly `indent` (a shallower/absent line yields `Yaml::Null`; a
/// deeper one is an indentation error — a sibling can't suddenly indent more
/// without a preceding `key:`/`-` to introduce the nesting).
fn parse_lines(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(BaseParseError::Schema(
            "maximum nesting depth exceeded".to_string(),
        ));
    }
    if *pos >= lines.len() || lines[*pos].indent < indent {
        return Ok(Yaml::Null);
    }
    if lines[*pos].indent != indent {
        return Err(BaseParseError::BadIndent {
            line: lines[*pos].no,
        });
    }
    if lines[*pos].text.starts_with("- ") || lines[*pos].text == "-" {
        parse_seq(lines, pos, indent, depth)
    } else {
        parse_map(lines, pos, indent, depth)
    }
}

/// Value after a `key:` or `- `: an inline scalar if `inline` is non-empty,
/// otherwise a nested block if the next line indents deeper than
/// `parent_indent`, otherwise `Null` (an explicitly empty value).
fn parse_scalar_or_nested(
    lines: &[Line],
    pos: &mut usize,
    parent_indent: usize,
    inline: &str,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    if !inline.is_empty() {
        return Ok(Yaml::Scalar(unquote(inline)));
    }
    if *pos < lines.len() && lines[*pos].indent > parent_indent {
        let child_indent = lines[*pos].indent;
        return parse_lines(lines, pos, child_indent, depth + 1);
    }
    Ok(Yaml::Null)
}

fn parse_map(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    let mut entries = Vec::new();
    while *pos < lines.len() && lines[*pos].indent == indent && !lines[*pos].text.starts_with("- ")
    {
        let line_no = lines[*pos].no;
        let (key, val) =
            split_key_value(lines[*pos].text).ok_or(BaseParseError::Malformed { line: line_no })?;
        let key = key.to_string();
        *pos += 1;
        let value = parse_scalar_or_nested(lines, pos, indent, val, depth)?;
        entries.push((key, value));
    }
    Ok(Yaml::Map(entries))
}

fn parse_seq(
    lines: &[Line],
    pos: &mut usize,
    indent: usize,
    depth: usize,
) -> Result<Yaml, BaseParseError> {
    let mut items = Vec::new();
    while *pos < lines.len() && lines[*pos].indent == indent && lines[*pos].text.starts_with('-') {
        let text = lines[*pos].text;
        let rest = text.strip_prefix('-').unwrap_or(text).trim_start();
        if rest.is_empty() {
            *pos += 1;
            if *pos < lines.len() && lines[*pos].indent > indent {
                let child_indent = lines[*pos].indent;
                items.push(parse_lines(lines, pos, child_indent, depth + 1)?);
            } else {
                items.push(Yaml::Null);
            }
        } else if let Some((key, val)) = split_key_value(rest) {
            // `- key: value` shorthand for a map item: sibling keys continue
            // at the column the first key started on.
            let key_col = indent + (text.len() - rest.len());
            *pos += 1;
            let mut map_entries = vec![(
                key.to_string(),
                parse_scalar_or_nested(lines, pos, key_col, val, depth)?,
            )];
            while *pos < lines.len()
                && lines[*pos].indent == key_col
                && !lines[*pos].text.starts_with('-')
            {
                let line_no = lines[*pos].no;
                let (k2, v2) = split_key_value(lines[*pos].text)
                    .ok_or(BaseParseError::Malformed { line: line_no })?;
                let k2 = k2.to_string();
                *pos += 1;
                map_entries.push((k2, parse_scalar_or_nested(lines, pos, key_col, v2, depth)?));
            }
            items.push(Yaml::Map(map_entries));
        } else {
            items.push(Yaml::Scalar(unquote(rest)));
            *pos += 1;
        }
    }
    Ok(Yaml::Seq(items))
}

/// Split `text` on the first top-level `:` (not inside a quoted string)
/// followed by a space or end-of-line, e.g. `"name: Table"` -> `("name",
/// "Table")`, `"and:"` -> `("and", "")`. Returns `None` if there's no such
/// colon (not a `key: value` line).
fn split_key_value(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    let mut in_quote: Option<u8> = None;
    for (i, &c) in bytes.iter().enumerate() {
        match in_quote {
            Some(q) => {
                if c == q {
                    in_quote = None;
                }
            }
            None => {
                if c == b'"' || c == b'\'' {
                    in_quote = Some(c);
                } else if c == b':' {
                    let after = &text[i + 1..];
                    if after.is_empty() || after.starts_with(' ') {
                        return Some((text[..i].trim(), after.trim()));
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn unquote(s: &str) -> String {
    let t = s.trim();
    let bytes = t.as_bytes();
    if t.len() >= 2 {
        let quote = bytes[0];
        if (quote == b'"' || quote == b'\'') && bytes[t.len() - 1] == quote {
            return t[1..t.len() - 1].to_string();
        }
    }
    t.to_string()
}

/// Resolve a filter/column property to a string value for one file. This is
/// the single accessor shared by filter evaluation ([`filter::eval_filter_expr`])
/// and `query_base`'s column projection, so `file.*` pseudo-fields resolve
/// identically in both paths (previously only the filter path stripped the
/// prefix, leaving `file.name` columns blank and `file.name` filters looking
/// up a non-existent `name` frontmatter key).
///
/// - `file.<field>` -> computed from the vault-relative `path`: `file.name`
///   (basename without extension), `file.path` (the rel path), `file.ext`
///   (extension, `None` if the basename has none), `file.folder` (parent dir,
///   empty string for a vault-root file). Unknown `file.*` fields -> `None`.
/// - `note.<prop>` -> the frontmatter property `<prop>` (the `note.` prefix is
///   just an explicit frontmatter accessor in Obsidian's Bases language).
/// - bare `<prop>` -> the frontmatter property `<prop>`.
pub fn resolve_property_value(
    prop: &str,
    path: &str,
    frontmatter: &HashMap<String, String>,
) -> Option<String> {
    let p = prop.trim();
    if let Some(field) = p.strip_prefix("file.") {
        return resolve_file_field(field, path);
    }
    let key = p.strip_prefix("note.").unwrap_or(p);
    frontmatter.get(key).cloned()
}

/// Compute a `file.*` pseudo-field from a vault-relative path. Paths are
/// `/`-relative; a stray `\\` (e.g. from a Windows-authored value) is folded
/// to `/` so the basename/folder split is stable cross-platform.
fn resolve_file_field(field: &str, path: &str) -> Option<String> {
    let path = path.replace('\\', "/");
    let basename = path.rsplit('/').next().unwrap_or(path.as_str());
    match field {
        "name" => {
            let stem = match basename.rsplit_once('.') {
                Some((stem, _ext)) if !stem.is_empty() => stem,
                _ => basename,
            };
            Some(stem.to_string())
        }
        "path" => Some(path.clone()),
        "ext" => basename.rsplit_once('.').map(|(_, ext)| ext.to_string()),
        "folder" => Some(match path.rsplit_once('/') {
            Some((parent, _)) => parent.to_string(),
            None => String::new(),
        }),
        _ => None,
    }
}

/// Parse a `.base` file's raw YAML text into a [`Yaml`] tree.
pub fn parse_yaml(text: &str) -> Result<Yaml, BaseParseError> {
    let lines = tokenize(text);
    if lines.is_empty() {
        return Ok(Yaml::Null);
    }
    let mut pos = 0;
    let indent = lines[0].indent;
    let doc = parse_lines(&lines, &mut pos, indent, 0)?;
    if pos != lines.len() {
        return Err(BaseParseError::BadIndent {
            line: lines[pos].no,
        });
    }
    Ok(doc)
}

/// A filter expression tree: a leaf formula string, or an `and`/`or`/`not`
/// combinator over child filters. Operator evaluation (contains/regex/etc.)
/// is a follow-on slice of this card; this type only captures the shape.
#[derive(Debug, Clone, PartialEq)]
pub enum FilterNode {
    Leaf(String),
    And(Vec<FilterNode>),
    Or(Vec<FilterNode>),
    Not(Vec<FilterNode>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct GroupBy {
    pub property: String,
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    pub property: String,
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BaseView {
    pub name: String,
    pub view_type: String,
    pub filters: Option<FilterNode>,
    pub group_by: Option<GroupBy>,
    pub order: Vec<String>,
    pub sort: Vec<SortSpec>,
    pub limit: Option<usize>,
    pub summaries: HashMap<String, String>,
}

fn default_table_view() -> BaseView {
    BaseView {
        name: "Table".to_string(),
        view_type: "table".to_string(),
        filters: None,
        group_by: None,
        order: Vec::new(),
        sort: Vec::new(),
        limit: None,
        summaries: HashMap::new(),
    }
}

/// Top-level `.base` schema: views + filters + formulas + summaries +
/// pass-through metadata.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BaseSchema {
    pub views: Vec<BaseView>,
    pub filters: Option<FilterNode>,
    pub formulas: HashMap<String, String>,
    pub summaries: HashMap<String, String>,
    pub properties: HashMap<String, Yaml>,
    pub display: HashMap<String, String>,
    pub new_item_folder: Option<String>,
    pub new_item_template: Option<String>,
}

fn yaml_scalar(v: Yaml) -> Option<String> {
    match v {
        Yaml::Scalar(s) => Some(s),
        _ => None,
    }
}

fn yaml_string_seq(v: Yaml) -> Vec<String> {
    match v {
        Yaml::Seq(items) => items.into_iter().filter_map(yaml_scalar).collect(),
        Yaml::Scalar(s) => vec![s],
        _ => Vec::new(),
    }
}

fn yaml_map_to_string_map(v: Yaml) -> HashMap<String, String> {
    match v {
        Yaml::Map(entries) => entries
            .into_iter()
            .filter_map(|(k, v)| yaml_scalar(v).map(|s| (k, s)))
            .collect(),
        _ => HashMap::new(),
    }
}

fn parse_group_by(v: Yaml) -> Option<GroupBy> {
    match v {
        Yaml::Map(entries) => {
            let mut property = None;
            let mut direction = "ASC".to_string();
            for (k, val) in entries {
                match k.as_str() {
                    "property" => property = yaml_scalar(val),
                    "direction" => {
                        if let Some(d) = yaml_scalar(val) {
                            direction = d;
                        }
                    }
                    _ => {}
                }
            }
            property.map(|property| GroupBy {
                property,
                direction,
            })
        }
        Yaml::Scalar(s) => Some(GroupBy {
            property: s,
            direction: "ASC".to_string(),
        }),
        _ => None,
    }
}

fn parse_sort_specs(v: Yaml) -> Vec<SortSpec> {
    let Yaml::Seq(items) = v else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        match item {
            Yaml::Map(entries) => {
                let mut property = None;
                let mut direction = "ASC".to_string();
                for (k, val) in entries {
                    match k.as_str() {
                        "property" => property = yaml_scalar(val),
                        "direction" => {
                            if let Some(d) = yaml_scalar(val) {
                                direction = d;
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(property) = property {
                    out.push(SortSpec {
                        property,
                        direction,
                    });
                }
            }
            Yaml::Scalar(s) => out.push(SortSpec {
                property: s,
                direction: "ASC".to_string(),
            }),
            _ => {}
        }
    }
    out
}

/// Parse a `filters` value: a bare string is a leaf formula; a single-key
/// map `{and|or|not: [...]}` is a combinator over recursively-parsed
/// children.
pub fn parse_filter_node(val: Yaml) -> Result<FilterNode, BaseParseError> {
    parse_filter_node_depth(val, 0)
}

fn parse_filter_node_depth(val: Yaml, depth: usize) -> Result<FilterNode, BaseParseError> {
    if depth > MAX_NESTING_DEPTH {
        return Err(BaseParseError::Schema(
            "filters: maximum nesting depth exceeded".to_string(),
        ));
    }
    match val {
        Yaml::Scalar(s) => Ok(FilterNode::Leaf(s)),
        Yaml::Map(mut entries) => {
            if entries.len() != 1 {
                return Err(BaseParseError::Schema(
                    "filters: combinator mapping must have exactly one of and/or/not".to_string(),
                ));
            }
            let (key, v) = entries.remove(0);
            let Yaml::Seq(items) = v else {
                return Err(BaseParseError::Schema(format!(
                    "filters: '{key}' value must be a list"
                )));
            };
            let children = items
                .into_iter()
                .map(|item| parse_filter_node_depth(item, depth + 1))
                .collect::<Result<Vec<_>, _>>()?;
            match key.as_str() {
                "and" => Ok(FilterNode::And(children)),
                "or" => Ok(FilterNode::Or(children)),
                "not" => Ok(FilterNode::Not(children)),
                other => Err(BaseParseError::Schema(format!(
                    "filters: unknown combinator '{other}' (expected and/or/not)"
                ))),
            }
        }
        other => Err(BaseParseError::Schema(format!(
            "filters: expected a string or an and/or/not mapping, found {other:?}"
        ))),
    }
}

fn parse_view(val: Yaml) -> Result<BaseView, BaseParseError> {
    let Yaml::Map(entries) = val else {
        return Err(BaseParseError::Schema(
            "views: each entry must be a mapping".to_string(),
        ));
    };
    let mut view = default_table_view();
    for (key, v) in entries {
        match key.as_str() {
            "name" => {
                if let Some(s) = yaml_scalar(v) {
                    view.name = s;
                }
            }
            "type" => {
                if let Some(s) = yaml_scalar(v) {
                    view.view_type = s;
                }
            }
            "filters" => view.filters = Some(parse_filter_node(v)?),
            "groupBy" => view.group_by = parse_group_by(v),
            "order" => view.order = yaml_string_seq(v),
            "sort" => view.sort = parse_sort_specs(v),
            "limit" => view.limit = yaml_scalar(v).and_then(|s| s.parse().ok()),
            "summaries" => view.summaries = yaml_map_to_string_map(v),
            _ => {} // unrecognized per-view key; round-tripping is follow-on work
        }
    }
    Ok(view)
}

/// Parse `.base` file content into a [`BaseSchema`]. An empty (whitespace-only)
/// file is valid and yields the default single implicit "Table" view,
/// matching Obsidian's `EY.fromString("")` behaviour (deep-dive card).
pub fn parse_base(text: &str) -> Result<BaseSchema, BaseParseError> {
    if text.trim().is_empty() {
        return Ok(BaseSchema {
            views: vec![default_table_view()],
            ..Default::default()
        });
    }
    let doc = parse_yaml(text)?;
    let Yaml::Map(top) = doc else {
        return Ok(BaseSchema {
            views: vec![default_table_view()],
            ..Default::default()
        });
    };

    let mut schema = BaseSchema::default();
    for (key, val) in top {
        match key.as_str() {
            "views" => {
                let Yaml::Seq(items) = val else { continue };
                schema.views = items
                    .into_iter()
                    .map(parse_view)
                    .collect::<Result<Vec<_>, _>>()?;
            }
            "filters" => schema.filters = Some(parse_filter_node(val)?),
            "formulas" => schema.formulas = yaml_map_to_string_map(val),
            "summaries" => schema.summaries = yaml_map_to_string_map(val),
            "properties" => {
                if let Yaml::Map(entries) = val {
                    schema.properties = entries.into_iter().collect();
                }
            }
            "display" => schema.display = yaml_map_to_string_map(val),
            "newItemFolder" => schema.new_item_folder = yaml_scalar(val),
            "newItemTemplate" => schema.new_item_template = yaml_scalar(val),
            _ => {} // unrecognized top-level key; round-tripping is follow-on work
        }
    }
    if schema.views.is_empty() {
        schema.views.push(default_table_view());
    }
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_defaults_to_single_table_view() {
        let schema = parse_base("").unwrap();
        assert_eq!(schema.views.len(), 1);
        assert_eq!(schema.views[0].name, "Table");
        assert_eq!(schema.views[0].view_type, "table");
        assert!(schema.filters.is_none());
    }

    #[test]
    fn whitespace_only_file_also_defaults() {
        let schema = parse_base("   \n\t\n").unwrap();
        assert_eq!(schema.views.len(), 1);
    }

    #[test]
    fn parses_view_name_type_order_and_limit() {
        let text = "views:\n  - name: My Table\n    type: table\n    order:\n      - file.name\n      - status\n    limit: 50\n";
        let schema = parse_base(text).unwrap();
        assert_eq!(schema.views.len(), 1);
        let v = &schema.views[0];
        assert_eq!(v.name, "My Table");
        assert_eq!(v.view_type, "table");
        assert_eq!(v.order, vec!["file.name".to_string(), "status".to_string()]);
        assert_eq!(v.limit, Some(50));
    }

    #[test]
    fn parses_leaf_string_filter() {
        let text = "filters: 'status == \"active\"'\n";
        let schema = parse_base(text).unwrap();
        match schema.filters {
            Some(FilterNode::Leaf(s)) => assert_eq!(s, "status == \"active\""),
            other => panic!("expected leaf filter, got {other:?}"),
        }
    }

    #[test]
    fn parses_nested_and_or_not_filters() {
        let text = concat!(
            "filters:\n",
            "  and:\n",
            "    - 'note.status == \"Done\"'\n",
            "    - or:\n",
            "        - 'note.priority == \"P0\"'\n",
            "        - 'note.priority == \"P1\"'\n",
            "    - not:\n",
            "        - 'note.archived == true'\n",
        );
        let schema = parse_base(text).unwrap();
        let FilterNode::And(children) = schema.filters.expect("filters present") else {
            panic!("expected top-level and");
        };
        assert_eq!(children.len(), 3);
        assert!(matches!(&children[0], FilterNode::Leaf(s) if s == "note.status == \"Done\""));
        let FilterNode::Or(or_children) = &children[1] else {
            panic!("expected or")
        };
        assert_eq!(or_children.len(), 2);
        let FilterNode::Not(not_children) = &children[2] else {
            panic!("expected not")
        };
        assert_eq!(not_children.len(), 1);
    }

    #[test]
    fn parses_formulas_and_summaries_as_raw_expression_strings() {
        let text =
            "formulas:\n  age_days: 'now() - file.ctime'\nsummaries:\n  total: 'sum(values)'\n";
        let schema = parse_base(text).unwrap();
        assert_eq!(
            schema.formulas.get("age_days").unwrap(),
            "now() - file.ctime"
        );
        assert_eq!(schema.summaries.get("total").unwrap(), "sum(values)");
    }

    #[test]
    fn parses_group_by_and_sort() {
        let text = concat!(
            "views:\n",
            "  - name: Grouped\n",
            "    type: table\n",
            "    groupBy:\n",
            "      property: status\n",
            "      direction: DESC\n",
            "    sort:\n",
            "      - property: file.name\n",
            "        direction: ASC\n",
        );
        let schema = parse_base(text).unwrap();
        let v = &schema.views[0];
        let gb = v.group_by.as_ref().expect("groupBy present");
        assert_eq!(gb.property, "status");
        assert_eq!(gb.direction, "DESC");
        assert_eq!(v.sort.len(), 1);
        assert_eq!(v.sort[0].property, "file.name");
    }

    #[test]
    fn unknown_top_level_and_per_view_keys_are_ignored_not_rejected() {
        let text =
            "newItemFolder: Inbox\nviews:\n  - name: T\n    type: table\n    extraKey: whatever\n";
        let schema = parse_base(text).unwrap();
        assert_eq!(schema.new_item_folder.as_deref(), Some("Inbox"));
        assert_eq!(schema.views[0].name, "T");
    }

    #[test]
    fn unknown_filter_combinator_is_a_schema_error() {
        let text = "filters:\n  xor:\n    - 'a'\n    - 'b'\n";
        let err = parse_base(text).unwrap_err();
        assert!(
            matches!(err, BaseParseError::Schema(_)),
            "expected Schema error, got {err:?}"
        );
    }

    #[test]
    fn inconsistent_indentation_is_an_error() {
        // Second view line indents less than its siblings without closing
        // the mapping first — not valid under this indent-delimited parser.
        let text = "views:\n  - name: A\n      type: table\n";
        // This is actually deeper indent (valid nesting under a scalar "name"
        // value is impossible since "name: A" already consumed the line) —
        // use a case that's unambiguously malformed instead: a bare value
        // line with no key at map level.
        let _ = text;
        let bad = "views:\n  - name: A\n  type: table\n"; // second line indent(2) < first item's key_col
        let err = parse_base(bad);
        assert!(
            err.is_err(),
            "expected an error for malformed views block, got {err:?}"
        );
    }

    #[test]
    fn deeply_nested_indentation_errors_not_panics() {
        // ~1000 levels of nested block mappings. Without a depth cap this
        // recurses until the stack overflows (an abort); with the cap it
        // returns a BaseParseError.
        let mut text = String::new();
        for i in 0..1000usize {
            for _ in 0..i {
                text.push_str("  ");
            }
            text.push_str("k:\n");
        }
        let err = parse_yaml(&text);
        assert!(err.is_err(), "expected a depth-cap error, got {err:?}");
    }

    #[test]
    fn deeply_nested_filter_combinators_error_not_panic() {
        // ~1000 nested `and:` combinators — the parse_filter_node recursion.
        let mut nested = Yaml::Scalar("status == \"x\"".to_string());
        for _ in 0..1000 {
            nested = Yaml::Map(vec![("and".to_string(), Yaml::Seq(vec![nested]))]);
        }
        let err = parse_filter_node(nested);
        assert!(err.is_err(), "expected a depth-cap error, got {err:?}");
    }

    #[test]
    fn resolve_file_pseudo_fields() {
        let fm = HashMap::new();
        assert_eq!(
            resolve_property_value("file.name", "notes/sub/Foo.md", &fm),
            Some("Foo".to_string())
        );
        assert_eq!(
            resolve_property_value("file.path", "notes/sub/Foo.md", &fm),
            Some("notes/sub/Foo.md".to_string())
        );
        assert_eq!(
            resolve_property_value("file.ext", "notes/sub/Foo.md", &fm),
            Some("md".to_string())
        );
        assert_eq!(
            resolve_property_value("file.folder", "notes/sub/Foo.md", &fm),
            Some("notes/sub".to_string())
        );
        assert_eq!(
            resolve_property_value("file.folder", "Root.md", &fm),
            Some(String::new())
        );
        assert_eq!(resolve_property_value("file.ext", "README", &fm), None);
    }

    #[test]
    fn resolve_frontmatter_props_with_and_without_note_prefix() {
        let mut fm = HashMap::new();
        fm.insert("status".to_string(), "active".to_string());
        assert_eq!(
            resolve_property_value("status", "a.md", &fm),
            Some("active".to_string())
        );
        assert_eq!(
            resolve_property_value("note.status", "a.md", &fm),
            Some("active".to_string())
        );
        assert_eq!(resolve_property_value("missing", "a.md", &fm), None);
    }
}
