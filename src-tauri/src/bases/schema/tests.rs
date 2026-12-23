use super::parser::{parse_base, parse_filter_node};
use super::types::FilterNode;
use crate::bases::filter::eval_filter_node;
use crate::bases::yaml::{parse_yaml, Yaml};
use crate::bases::BaseParseError;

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
    let text = "formulas:\n  age_days: 'now() - file.ctime'\nsummaries:\n  total: 'sum(values)'\n";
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
    let bad = "views:\n  - name: A\n  type: table\n";
    let err = parse_base(bad);
    assert!(
        err.is_err(),
        "expected an error for malformed views block, got {err:?}"
    );
}

#[test]
fn deeply_nested_indentation_errors_not_panics() {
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
    let mut nested = Yaml::Scalar("status == \"x\"".to_string());
    for _ in 0..1000 {
        nested = Yaml::Map(vec![("and".to_string(), Yaml::Seq(vec![nested]))]);
    }
    let err = parse_filter_node(nested);
    assert!(err.is_err(), "expected a depth-cap error, got {err:?}");
}

#[test]
fn keeps_group_order_and_unknown_view_keys() {
    let schema = parse_base(concat!(
        "views:\n",
        "  - type: kanban\n",
        "    name: Board\n",
        "    groupOrder:\n",
        "      - Done\n",
        "      - Todo\n",
        "    hiddenGroups: x\n",
    ))
    .unwrap();
    let v = &schema.views[0];
    assert_eq!(v.group_order, vec!["Done".to_string(), "Todo".to_string()]);
    assert!(v.extra.iter().any(|(k, _)| k == "hiddenGroups"));
}

#[test]
fn quoted_scalars_resolve_their_escapes() {
    let schema = parse_base(concat!(
        "filters:\n",
        "  and:\n",
        r#"    - "status == \"a: b\"""#,
        "\n",
        r#"    - 'title == "it''s"'"#,
        "\n",
        "formulas:\n",
        r#"  label: "if(done, \"yes\", 'no')""#,
        "\n",
        r#"  path: "a\\b\/c\td\qe""#,
        "\n",
    ))
    .unwrap();
    let filters = schema.filters.unwrap();
    let note = |status: &str| {
        [("status", status), ("title", "it's")]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    assert!(eval_filter_node(&filters, "n.md", &note("a: b")).unwrap());
    assert!(!eval_filter_node(&filters, "n.md", &note("other")).unwrap());
    assert_eq!(schema.formulas["label"], "if(done, \"yes\", 'no')");
    // An escape this reader does not know stays as written.
    assert_eq!(schema.formulas["path"], "a\\b/c\td\\qe");
}

/// Not valid YAML, but it has always been read by stripping the outer pair.
#[test]
fn unescaped_inner_quotes_are_still_accepted() {
    let schema = parse_base("filters: \"status == \"active\"\"\n").unwrap();
    assert_eq!(
        schema.filters,
        Some(FilterNode::Leaf("status == \"active\"".to_string()))
    );
}
