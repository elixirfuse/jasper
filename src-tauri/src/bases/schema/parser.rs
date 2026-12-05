use super::types::{default_table_view, BaseSchema, BaseView, FilterNode, GroupBy, SortSpec};
use crate::bases::yaml::{parse_yaml, Yaml};
use crate::bases::{BaseParseError, MAX_NESTING_DEPTH};
use std::collections::HashMap;

/// Extracts a scalar string value from the given Yaml node.
/// Returns `None` if the node is not a scalar.
pub fn yaml_scalar(v: Yaml) -> Option<String> {
    match v {
        Yaml::Scalar(s) => Some(s),
        _ => None,
    }
}

/// Extracts a sequence of strings from the given Yaml node.
/// If the node is a scalar, returns a sequence containing only that scalar.
/// Otherwise, returns an empty list.
pub fn yaml_string_seq(v: Yaml) -> Vec<String> {
    match v {
        Yaml::Seq(items) => items.into_iter().filter_map(yaml_scalar).collect(),
        Yaml::Scalar(s) => vec![s],
        _ => Vec::new(),
    }
}

/// Converts a Yaml map node into a HashMap mapping string keys to string values.
/// Only preserves entries where the value resolves to a scalar.
pub fn yaml_map_to_string_map(v: Yaml) -> HashMap<String, String> {
    match v {
        Yaml::Map(entries) => entries
            .into_iter()
            .filter_map(|(k, v)| yaml_scalar(v).map(|s| (k, s)))
            .collect(),
        _ => HashMap::new(),
    }
}

/// Parses a grouping specification from the given Yaml node.
/// Accepts either a mapping (with "property" and optional "direction") or a bare scalar representing the property name.
pub fn parse_group_by(v: Yaml) -> Option<GroupBy> {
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

/// Parses a list of sorting specifications from the given Yaml node.
/// Accepts a sequence of mappings (with "property" and optional "direction") or bare scalars.
pub fn parse_sort_specs(v: Yaml) -> Vec<SortSpec> {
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
            "groupOrder" => view.group_order = yaml_string_seq(v),
            _ => view.extra.push((key, v)),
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
