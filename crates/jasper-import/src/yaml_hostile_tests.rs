//! Round-trip and hostile-input tests for the YAML subset: every value the
//! emitter writes must re-parse to itself, and plain scalars must keep the
//! type a note author meant.

use super::*;
use serde_json::{json, Map, Value as Json};

fn rt(value: Json) -> Json {
    let mut map = Map::new();
    map.insert("k".into(), value);
    let text = emit_document(&Yaml::from_json_map(map));
    let parsed = parse_yaml(&text).unwrap_or_else(|| panic!("emitted doc does not parse:\n{text}"));
    yaml_to_json_map(&parsed).expect("map")["k"].clone()
}

#[test]
fn infinity_and_nan_words_stay_strings() {
    // `str::parse::<f64>` accepts these spellings; YAML does not, and a
    // non-finite float became JSON null, silently erasing the value.
    for word in [
        "Infinity",
        "infinity",
        "inf",
        "-inf",
        "NaN",
        "nan",
        "+Infinity",
    ] {
        let parsed = parse_yaml(&format!("title: {word}")).unwrap();
        assert_eq!(
            yaml_to_json_map(&parsed).unwrap()["title"],
            json!(word),
            "{word}"
        );
    }
    // Real floats are unaffected.
    let parsed = parse_yaml("a: 1.5\nb: 2e3").unwrap();
    let map = yaml_to_json_map(&parsed).unwrap();
    assert_eq!(map["a"], json!(1.5));
    assert_eq!(map["b"], json!(2000.0));
}

#[test]
fn nested_lists_inside_lists_round_trip() {
    let value = json!([["a", "b"], ["c"]]);
    assert_eq!(rt(value.clone()), value);
    let value = json!([[["deep"]]]);
    assert_eq!(rt(value.clone()), value);
}

#[test]
fn wikilink_list_items_with_mapping_or_comment_markers_round_trip() {
    for s in ["[[note|Re: stuff]]", "[[a # b]]", "[[x]]"] {
        assert_eq!(rt(json!([s])), json!([s]), "{s} in a list");
        assert_eq!(rt(json!(s)), json!(s), "{s} as a value");
    }
}

#[test]
fn multiline_strings_with_leading_spaces_round_trip() {
    for s in [
        "  indented\nnext",
        "\n  after blank\nx",
        "a\r\nb",
        "a\rb\nc",
    ] {
        assert_eq!(rt(json!(s)), json!(s), "{s:?}");
        assert_eq!(rt(json!([s])), json!([s]), "{s:?} in a list");
    }
}

#[test]
fn tricky_scalars_round_trip() {
    for s in [
        "",
        " ",
        "-",
        "- x",
        "?",
        ": x",
        "a: b",
        "a:",
        "#x",
        "a #b",
        "'q'",
        "\"q\"",
        "123",
        "1.5",
        "1e3",
        "true",
        "null",
        "~",
        "yes",
        "0x1F",
        "[a]",
        "{a: b}",
        "tab\there",
        "nul\u{0}byte",
        "bell\u{7}",
        "del\u{7f}",
        "back\\slash",
        "\u{1F642} emoji",
    ] {
        assert_eq!(rt(json!(s)), json!(s), "{s:?}");
        assert_eq!(rt(json!([s])), json!([s]), "{s:?} in a list");
    }
}

#[test]
fn tricky_keys_round_trip() {
    for k in ["a: b", "-", "#k", "", "x\ny", "q\"uote", "it's", "[k]"] {
        let mut map = Map::new();
        map.insert(k.to_string(), json!("v"));
        let text = emit_document(&Yaml::from_json_map(map.clone()));
        let parsed = parse_yaml(&text).unwrap_or_else(|| panic!("{k:?}:\n{text}"));
        assert_eq!(yaml_to_json_map(&parsed).unwrap(), map, "{k:?}");
    }
}

#[test]
fn hostile_inputs_fail_closed_without_panicking() {
    let deep_flow = format!("k: {}x{}", "[".repeat(10_000), "]".repeat(10_000));
    let deep_block: String = (0..2_000)
        .map(|i| format!("{}k{i}:\n", " ".repeat(i)))
        .collect();
    let deep_dash: String = (0..2_000)
        .map(|i| format!("{}-\n", "  ".repeat(i)))
        .collect();
    for text in [
        deep_flow.as_str(),
        deep_block.as_str(),
        deep_dash.as_str(),
        "k: \"unterminated",
        "k: 'unterminated",
        "k: \"\\",
        "k: \"\\u12\"",
        "k: \"\\UFFFFFFFF\"",
        "k: \"\\uD800\"",
        "- \u{e9}: \u{e9}",
        "\u{e9}",
        "k: |9\n          x",
        "k: >+\n\n\n",
        "k: {a, b: , : c}",
        "k: [,,,]",
    ] {
        let _ = parse_yaml(text);
    }
    // Oversized documents are refused outright.
    assert!(parse_yaml(&"a".repeat(super::MAX_YAML_BYTES + 1)).is_none());
}
