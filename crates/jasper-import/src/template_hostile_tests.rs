//! Hostile-input tests for the template engine: CSV headers and cell values
//! are attacker-controlled and flow into generated templates and YAML.

use super::*;
use serde_json::{json, Map};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

#[test]
fn header_with_closing_braces_still_resolves_its_column() {
    // `source_variable_expression("a}}b")` used to embed a raw `}}`, which
    // closed the placeholder early and leaked template text into the note.
    let header = "a}}b";
    let template = format!("{{{{{}}}}}", source_variable_expression(header));
    let mut data = BTreeMap::new();
    data.insert(header.to_string(), "cell".to_string());
    assert_eq!(apply_template(&template, &data), "cell");

    let mut source = Map::new();
    source.insert(header.to_string(), json!("cell"));
    let mut vars = Map::new();
    merge_variables(&mut vars, &source);
    assert_eq!(render_template(&template, &vars), "cell");
}

#[test]
fn unclosed_placeholders_render_in_linear_time() {
    // Every `{{` searched to the end of the template for a `}}`: O(n^2).
    let template = "{{".repeat(200_000);
    let vars = Map::new();
    let data = BTreeMap::new();
    let started = Instant::now();
    assert_eq!(render_template(&template, &vars), template);
    assert_eq!(apply_template(&template, &data), template);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn placeholders_holding_a_brace_render_in_linear_time() {
    // `{{` runs ending in `}x}}`: every `{{` scanned to the far `}`.
    let template = format!("{}}}x}}}}", "{{".repeat(200_000));
    let vars = Map::new();
    let data = BTreeMap::new();
    let started = Instant::now();
    assert_eq!(render_template(&template, &vars), template);
    assert_eq!(apply_template(&template, &data), template);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "took {:?}",
        started.elapsed()
    );
}

#[test]
fn numeric_cells_with_surrounding_newlines_keep_frontmatter_valid() {
    // A numeric value was emitted bare and untrimmed, so "\n5" split the
    // property line and broke the whole frontmatter block.
    let mut data = BTreeMap::new();
    data.insert("n".to_string(), "\n5\n".to_string());
    let mut names = BTreeMap::new();
    names.insert("n".to_string(), "count".to_string());
    let mut values = BTreeMap::new();
    values.insert("n".to_string(), "{{n}}".to_string());
    let fm = generate_frontmatter(&data, &names, &values);
    let (map, _) = crate::util::parse_front_matter_block(&format!("{fm}\nbody"))
        .unwrap_or_else(|| panic!("frontmatter no longer parses:\n{fm}"));
    assert_eq!(map["count"], json!(5));
}

#[test]
fn yaml_property_quotes_carriage_returns_and_controls() {
    // A bare CR ends a plain scalar for YAML parsers; C0 controls are not
    // allowed in plain scalars at all.
    for value in ["a\rb", "a\u{0}b", "a\u{1b}b"] {
        let line = yaml_property_line("p", value);
        assert!(line.starts_with("p: \""), "{value:?} gave {line:?}");
    }
}

#[test]
fn date_filter_on_unusual_years_does_not_panic() {
    for value in [
        "0000-01-01T00:00:00+23:59",
        "9999-12-31T23:59:59-23:59",
        "-999-01-01",
        "2024-02-31",
    ] {
        let _ = format_date(value, "YYYY-MM-DD HH:mm:ss");
    }
}
