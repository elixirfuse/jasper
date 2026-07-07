// Per-vault types.json integration tests (EH-0008): round-trips the
// frontmatter property-type registry through load/save against a real
// on-disk temp vault via the public `jasper_lib::{load_types_config,
// save_types_config}` surface.
//
// The unit tests in `types_config::tests` cover the pure logic (missing
// file, missing/non-object `"types"` key, non-object file); this adds
// end-to-end on-disk coverage using the shared `common::build_vault()`
// fixture, plus a real-file-on-disk assertion of the envelope shape.

mod common;

use jasper_lib::{load_types_config, save_types_config};
use serde_json::{json, Map, Value};

#[test]
fn round_trips_types_json_through_load_and_save() {
    let (_guard, root) = common::build_vault();

    let mut types = Map::new();
    types.insert("Author".to_owned(), Value::String("text".to_owned()));
    types.insert("Due Date".to_owned(), Value::String("date".to_owned()));
    types.insert("Tags".to_owned(), Value::String("multitext".to_owned()));

    save_types_config(&root, &types).expect("save");
    let loaded = load_types_config(&root).expect("load");

    assert_eq!(loaded, types, "round-tripped map must match what was saved");

    // Confirm the on-disk envelope shape matches EH-0008's traced Obsidian
    // format: { "types": { "<PropertyName>": "<widgetType>" } }.
    let raw = std::fs::read_to_string(root.join(".jasper").join("types.json")).expect("read");
    let on_disk: Value = serde_json::from_str(&raw).expect("parse");
    assert_eq!(on_disk, json!({ "types": types }));
}

#[test]
fn load_with_no_jasper_dir_yields_empty_map() {
    let (_guard, root) = common::build_vault();
    // No .jasper/ at all — must not brick vault open.
    let loaded = load_types_config(&root).expect("load");
    assert!(loaded.is_empty());
}
