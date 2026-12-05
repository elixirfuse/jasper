use crate::bases::yaml::Yaml;
use std::collections::HashMap;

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

/// Specification for grouping view results by a property.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupBy {
    /// The name of the property to group by.
    pub property: String,
    /// The sort direction for the groups (e.g., "ASC" or "DESC").
    pub direction: String,
}

/// Specification for sorting view results by a property.
#[derive(Debug, Clone, PartialEq)]
pub struct SortSpec {
    /// The name of the property to sort by.
    pub property: String,
    /// The sort direction (e.g., "ASC" or "DESC").
    pub direction: String,
}

/// A parsed view definition from a `.base` file.
#[derive(Debug, Clone, PartialEq)]
pub struct BaseView {
    /// The display name of the view.
    pub name: String,
    /// The type of view (e.g., "table").
    pub view_type: String,
    /// Optional filter criteria for rows in this view.
    pub filters: Option<FilterNode>,
    /// Optional grouping specification.
    pub group_by: Option<GroupBy>,
    /// Ordered list of properties/columns to display in the view.
    pub order: Vec<String>,
    /// List of sorting specifications applied to the rows.
    pub sort: Vec<SortSpec>,
    /// Optional limit on the number of rows displayed.
    pub limit: Option<usize>,
    /// Summaries computed for columns in this view.
    pub summaries: HashMap<String, String>,
    /// Explicit group ordering (`groupOrder`, used by Kanban/board views):
    /// groups listed here come first, in this order.
    pub group_order: Vec<String>,
    /// Unrecognized per-view keys (kanban config, hidden groups, ...) kept
    /// verbatim so they are not silently dropped.
    pub extra: Vec<(String, Yaml)>,
}

/// Returns the default table view definition with name "Table" and type "table".
pub fn default_table_view() -> BaseView {
    BaseView {
        name: "Table".to_string(),
        view_type: "table".to_string(),
        filters: None,
        group_by: None,
        order: Vec::new(),
        sort: Vec::new(),
        limit: None,
        summaries: HashMap::new(),
        group_order: Vec::new(),
        extra: Vec::new(),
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
