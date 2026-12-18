use super::*;

#[test]
fn bundled_library_loads() {
    // `loaded()` panics on a bad library.json; this is where that shows up.
    let l = loaded();
    assert!(l.spec.get("components").is_some());
}

#[test]
fn renders_a_card_with_a_table() {
    let src = r#"root = Card("Sprint", [Table([Col("Task", ["a", "b"])]), Tag("ok", "green")])"#;
    let r = render_block(src);
    assert!(r.error_codes.is_empty(), "{:?}", r.error_codes);
    let root = r.root.expect("root");
    assert_eq!(root["type"], "Card");
    assert_eq!(root["props"]["title"], "Sprint");
    assert_eq!(root["props"]["children"][0]["type"], "Table");
    assert_eq!(root["props"]["children"][1]["props"]["color"], "green");
}

#[test]
fn the_example_in_the_prompt_renders_cleanly() {
    // The prompt teaches by this example; it must be valid against the library.
    let r = render_block(EXAMPLE);
    assert!(r.error_codes.is_empty(), "{:?}", r.error_codes);
    assert_eq!(r.root.expect("root")["type"], "Stack");
}

#[test]
fn an_unknown_component_is_an_error_not_a_render() {
    let r = render_block(r#"root = Script("alert(1)")"#);
    assert!(!r.error_codes.is_empty());
    let json = serde_json::to_string(&r).unwrap();
    assert!(!json.contains("\"type\":\"Script\""), "{json}");
}

#[test]
fn actions_and_tool_calls_never_reach_the_tree() {
    // No component takes an action, so these cannot attach to anything.
    let src = r#"root = Stack([Text("x")])
q = Query("delete_vault", {}, {rows: []})
go = @OpenUrl("javascript:alert(1)")"#;
    let json = serde_json::to_string(&render_block(src)).unwrap();
    assert!(!json.contains("OpenUrl"), "{json}");
    assert!(!json.contains("javascript:"), "{json}");
    assert!(!json.contains("delete_vault"), "{json}");
}

#[test]
fn errors_carry_codes_only() {
    let r = render_block("root = Card(");
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 2, "{json}");
    assert!(json["errorCodes"].is_array());
}

#[test]
fn an_oversized_block_is_refused_before_parsing() {
    let src = format!("root = Text(\"{}\")", "a".repeat(MAX_BLOCK_BYTES));
    let r = render_block(&src);
    assert_eq!(r.root, None);
    assert_eq!(r.error_codes, vec![LIMIT_CODE.to_owned()]);
}

#[test]
fn a_deeply_nested_block_returns_instead_of_overflowing() {
    // Over genui's 96-level parse cap: must come back as an error entry.
    let src = format!(
        "root = {}Text(\"x\"){}",
        "Stack([".repeat(200),
        "])".repeat(200)
    );
    let r = render_block(&src);
    assert!(!r.error_codes.is_empty());
}

#[test]
fn system_prompt_names_the_fence_and_every_component() {
    let p = system_prompt().unwrap();
    assert!(p.contains("```openui"));
    for name in [
        "Stack", "Card", "Text", "Tag", "Metric", "Progress", "Callout", "List", "Table", "Col",
        "NoteLink",
    ] {
        assert!(p.contains(name), "prompt lacks {name}");
    }
}
