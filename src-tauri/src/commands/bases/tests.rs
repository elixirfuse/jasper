use super::*;
use crate::bases::GroupBy;

fn row(path: &str, kv: &[(&str, &str)]) -> BaseQueryRow {
    BaseQueryRow {
        path: path.to_string(),
        frontmatter: kv
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    }
}

#[test]
fn limit_applies_after_sort() {
    let mut rows = vec![
        row("a.md", &[("rank", "1")]),
        row("b.md", &[("rank", "3")]),
        row("c.md", &[("rank", "2")]),
    ];
    let sort = [SortSpec {
        property: "rank".to_string(),
        direction: "DESC".to_string(),
    }];
    apply_sort_and_limit(&mut rows, &sort, Some(2));
    let paths: Vec<_> = rows.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(paths, ["b.md", "c.md"]);
}

#[test]
fn missing_values_group_separately_from_a_literal_none_value() {
    let rows = vec![
        row("a.md", &[("status", "todo")]),
        row("b.md", &[]),
        row("c.md", &[("status", "(none)")]),
        row("d.md", &[("status", "TODO")]),
    ];
    let gb = GroupBy {
        property: "status".to_string(),
        direction: "ASC".to_string(),
    };
    let groups = group_and_summarise(&rows, &gb, &HashMap::new(), &HashMap::new(), &[], &[]);
    let missing: Vec<_> = groups.iter().filter(|g| g.missing).collect();
    assert_eq!(missing.len(), 1);
    assert_eq!(missing[0].rows[0].path, "b.md");
    let literal = groups.iter().find(|g| !g.missing && g.key == "(none)");
    assert_eq!(literal.map(|g| g.rows.len()), Some(1));
    // Case-insensitive merge still applies to real values.
    let todo = groups.iter().find(|g| g.key.eq_ignore_ascii_case("todo"));
    assert_eq!(todo.map(|g| g.rows.len()), Some(2));
    // Serialized shape: `missing` only appears when true.
    let json = serde_json::to_value(&groups).unwrap();
    let flags: Vec<_> = json
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g.get("missing").is_some())
        .collect();
    assert_eq!(flags.iter().filter(|f| **f).count(), 1);
}

#[test]
fn project_file_columns_fills_file_and_note_columns() {
    let mut rows = vec![BaseQueryRow {
        path: "notes/sub/Foo.md".to_string(),
        frontmatter: HashMap::from([("status".to_string(), "active".to_string())]),
    }];
    let columns = vec![
        "file.name".to_string(),
        "file.folder".to_string(),
        "note.status".to_string(),
        "status".to_string(),
        "missing".to_string(),
    ];
    project_file_columns(&mut rows, &columns);
    let fm = &rows[0].frontmatter;
    assert_eq!(fm.get("file.name").map(String::as_str), Some("Foo"));
    assert_eq!(fm.get("file.folder").map(String::as_str), Some("notes/sub"));
    // `note.*` column resolves to the underlying frontmatter key and is
    // stored under the exact column key the frontend looks up (the bug:
    // the old file.*-only gate skipped it, leaving note.* columns blank).
    assert_eq!(fm.get("note.status").map(String::as_str), Some("active"));
    // Bare column re-inserts its frontmatter value (idempotent).
    assert_eq!(fm.get("status").map(String::as_str), Some("active"));
    // A missing property inserts nothing.
    assert!(!fm.contains_key("missing"));
}

fn sort(property: &str, direction: &str) -> SortSpec {
    SortSpec {
        property: property.to_string(),
        direction: direction.to_string(),
    }
}

fn paths(rows: &[BaseQueryRow]) -> Vec<&str> {
    rows.iter().map(|r| r.path.as_str()).collect()
}

#[test]
fn numbers_sort_by_value_so_the_limit_keeps_the_top_rows() {
    let make = || {
        vec![
            row("two.md", &[("rating", "2")]),
            row("nine.md", &[("rating", "9")]),
            row("none.md", &[]),
            row("ten.md", &[("rating", "10")]),
            row("eight.md", &[("rating", "8")]),
        ]
    };
    let mut rows = make();
    apply_sort_and_limit(&mut rows, &[sort("rating", "DESC")], Some(3));
    assert_eq!(paths(&rows), ["ten.md", "nine.md", "eight.md"]);
    // A note without the property stays first in ascending order.
    let mut rows = make();
    apply_sort_and_limit(&mut rows, &[sort("rating", "ASC")], Some(3));
    assert_eq!(paths(&rows), ["none.md", "two.md", "eight.md"]);
}

#[test]
fn text_sorts_without_splitting_upper_and_lower_case() {
    let mut rows = vec![
        row("z.md", &[("name", "Zebra")]),
        row("a.md", &[("name", "apple")]),
        row("m.md", &[("name", "Mango")]),
    ];
    apply_sort_and_limit(&mut rows, &[sort("name", "ASC")], None);
    assert_eq!(paths(&rows), ["a.md", "m.md", "z.md"]);
}

/// "Numeric if both parse, else text" is not a total order (`2 < 10 < 1a < 2`)
/// and `slice::sort_by` panics on one.
#[test]
fn sorting_mixed_values_is_a_total_order() {
    let values = [
        "2", "10", "1a", "", "nan", "inf", "-3", "B", "b", "1.5", "9z",
    ];
    let mut seed = 7u64;
    for _ in 0..300 {
        let mut rows: Vec<_> = (0..80)
            .map(|i| {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let v = values[(seed >> 33) as usize % values.len()];
                row(&format!("{i}.md"), &[("v", v)])
            })
            .collect();
        apply_sort_and_limit(&mut rows, &[sort("v", "ASC")], None);
        let sorted: Vec<_> = rows.iter().map(|r| r.frontmatter["v"].clone()).collect();
        let order = [
            "", "-3", "1.5", "2", "10", "1a", "9z", "B", "b", "inf", "nan",
        ];
        let ranks: Vec<_> = sorted
            .iter()
            .map(|v| order.iter().position(|o| o == v).unwrap())
            .collect();
        assert!(ranks.is_sorted(), "{sorted:?}");
    }
}

#[test]
fn numeric_group_keys_sort_by_value() {
    let rows = vec![
        row("a.md", &[("n", "10")]),
        row("b.md", &[("n", "2")]),
        row("c.md", &[]),
    ];
    let keys = |direction: &str| -> Vec<String> {
        let gb = GroupBy {
            property: "n".to_string(),
            direction: direction.to_string(),
        };
        group_and_summarise(&rows, &gb, &HashMap::new(), &HashMap::new(), &[], &[])
            .into_iter()
            .map(|g| g.key)
            .collect()
    };
    assert_eq!(keys("ASC"), ["(none)", "2", "10"]);
    assert_eq!(keys("DESC"), ["10", "2", "(none)"]);
}

#[test]
fn a_formula_that_is_not_a_column_still_sorts_groups_and_sums() {
    let rows = || {
        vec![
            row("a.md", &[("x", "1")]),
            row("b.md", &[("x", "30")]),
            row("c.md", &[("x", "4")]),
        ]
    };
    let run = |view: &str| {
        let schema = parse_base(&format!(
            "formulas:\n  score: x * 2\nviews:\n  - name: T\n    type: table\n    order:\n      - file.name\n{view}"
        ))
        .unwrap();
        shape_result(rows(), &schema, &schema.views[0])
    };

    let sorted = run("    sort:\n      - property: formula.score\n        direction: DESC\n");
    assert_eq!(paths(&sorted.rows), ["b.md", "c.md", "a.md"]);
    assert_eq!(sorted.columns, ["file.name"]);

    let grouped =
        run("    groupBy: formula.score\n    summaries:\n      total: sum(formula.score)\n");
    let groups: Vec<_> = grouped
        .groups
        .iter()
        .map(|g| (g.key.as_str(), g.missing, g.summaries["total"].as_str()))
        .collect();
    assert_eq!(
        groups,
        [("2", false, "2"), ("8", false, "8"), ("60", false, "60")]
    );
    assert_eq!(grouped.columns, ["file.name"]);

    // The summary's formula alone is enough to have it computed.
    let summed = run("    groupBy: file.ext\n    summaries:\n      total: sum(formula.score)\n");
    assert_eq!(summed.groups[0].summaries["total"], "70");
}

/// A formula with no result (error or missing input) belongs with the notes
/// that have no value, not in a group with a blank heading.
#[test]
fn rows_whose_group_formula_has_no_value_share_the_missing_group() {
    let schema = parse_base(
        "formulas:\n  score: x * 2\nviews:\n  - name: T\n    type: table\n    groupBy: formula.score\n",
    )
    .unwrap();
    let rows = vec![row("a.md", &[("x", "1")]), row("b.md", &[("x", "abc")])];
    let out = shape_result(rows, &schema, &schema.views[0]);
    let flags: Vec<_> = out
        .groups
        .iter()
        .map(|g| (g.key.as_str(), g.missing))
        .collect();
    assert_eq!(flags, [("(none)", true), ("2", false)]);
}
