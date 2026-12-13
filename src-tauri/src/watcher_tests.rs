//! Tests for `watcher.rs` (split out to keep the parent near the ~400-line guideline).

use super::*;
use serde_json::{json, Map, Value};

fn live_gen() -> WatchGen {
    let status = Arc::new(IndexStatus::default());
    let g = status.begin();
    WatchGen::new(status, g)
}

/// A watcher started for a vault the window has since left (teardown cancels
/// the generation, the next open begins a new one).
fn stale_gen() -> WatchGen {
    let status = Arc::new(IndexStatus::default());
    let g = status.begin();
    status.cancel();
    status.begin();
    WatchGen::new(status, g)
}

fn put_types(root: &std::path::Path, body: &str) {
    std::fs::create_dir_all(root.join(".jasper")).unwrap();
    std::fs::write(root.join(TYPES_REL), body).unwrap();
}

#[test]
fn reload_types_config_adopts_external_edit() {
    let dir = tempfile::tempdir().unwrap();
    let mut stale = Map::new();
    stale.insert("due".into(), json!("text"));
    let active = Mutex::new(stale);
    put_types(dir.path(), r#"{"types":{"due":"date","tags":"tags"}}"#);
    reload_types_config(dir.path(), &active, &live_gen());
    let got = active.lock().unwrap();
    assert_eq!(got.get("due"), Some(&Value::from("date")));
    assert_eq!(got.get("tags"), Some(&Value::from("tags")));
}

#[test]
fn build_change_batch_is_one_ordered_array() {
    assert!(build_change_batch(&[]).is_empty());
    let to_emit = vec![
        ("created", "a.md".to_string()),
        ("removed", "dir/b.md".to_string()),
        ("renamed", "c.canvas".to_string()),
    ];
    let v = serde_json::to_value(build_change_batch(&to_emit)).unwrap();
    assert_eq!(
        v,
        json!([
            {"kind": "created", "rel_path": "a.md"},
            {"kind": "removed", "rel_path": "dir/b.md"},
            {"kind": "renamed", "rel_path": "c.canvas"},
        ])
    );
}

#[test]
fn reload_types_config_keeps_registry_on_parse_error() {
    let dir = tempfile::tempdir().unwrap();
    let mut current = Map::new();
    current.insert("due".into(), json!("date"));
    let active = Mutex::new(current.clone());
    put_types(dir.path(), "{not json");
    reload_types_config(dir.path(), &active, &live_gen());
    assert_eq!(*active.lock().unwrap(), current);
}

#[test]
fn plugin_data_id_matches_only_direct_plugin_data_json() {
    assert_eq!(
        plugin_data_id(".jasper/plugins/reading-time/data.json"),
        Some("reading-time")
    );
    assert_eq!(plugin_data_id(".jasper/plugins/a/b/data.json"), None);
    assert_eq!(plugin_data_id(".jasper/plugins//data.json"), None);
    assert_eq!(plugin_data_id(".jasper/plugins/reading-time/main.js"), None);
}

#[test]
fn suppressed_event_is_revived_only_when_content_changed() {
    let dir = tempfile::tempdir().unwrap();
    // Vault roots are canonical in production (macOS /var is a symlink).
    let root = dir.path().canonicalize().unwrap();
    let note = root.join("a.md");
    std::fs::write(&note, "ours").unwrap();
    let cache = RwLock::new(MetadataCache::build(&root).unwrap());
    let batch = vec![("modified", "a.md".to_string())];

    let mut emit = Vec::new();
    revive_external_edits(&root, &cache, &batch, &mut emit, &live_gen());
    assert!(emit.is_empty(), "a plain echo stays suppressed");

    std::fs::write(&note, "someone else's longer text").unwrap();
    revive_external_edits(&root, &cache, &batch, &mut emit, &live_gen());
    assert_eq!(emit, batch);
}

// ── Data-loss regression (2026-12-13): a previous vault's watcher callback
// still running after a vault switch must not write into the shared state the
// window's NEW vault now uses.

#[test]
fn stale_watcher_does_not_swap_shared_state() {
    let slot = Mutex::new(1);
    assert!(!swap_if_live(&stale_gen(), &slot, 2));
    assert_eq!(*slot.lock().unwrap(), 1);
    assert!(swap_if_live(&live_gen(), &slot, 3));
    assert_eq!(*slot.lock().unwrap(), 3);
}

#[test]
fn stale_watcher_does_not_reload_types_into_new_vault() {
    let dir = tempfile::tempdir().unwrap();
    let mut current = Map::new();
    current.insert("due".into(), json!("date"));
    let active = Mutex::new(current.clone());
    put_types(dir.path(), r#"{"types":{"old_vault":"text"}}"#);
    reload_types_config(dir.path(), &active, &stale_gen());
    assert_eq!(*active.lock().unwrap(), current);
}

#[test]
fn stale_watcher_does_not_index_old_vault_notes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "old vault note").unwrap();
    let batch = vec![("created", "a.md".to_string())];

    let cache = RwLock::new(MetadataCache::default());
    reindex_batch(&root, &cache, &batch, &stale_gen());
    assert!(cache.read().unwrap().content_hash("a.md").is_none());

    // Bulk path (above the threshold) swaps the whole cache: also skipped.
    let many: Vec<(&'static str, String)> = (0..=WATCHER_REBUILD_THRESHOLD)
        .map(|i| {
            let rel = format!("n{i}.md");
            std::fs::write(root.join(&rel), "x").unwrap();
            ("created", rel)
        })
        .collect();
    reindex_batch(&root, &cache, &many, &stale_gen());
    assert!(cache.read().unwrap().content_hash("n0.md").is_none());

    // A live watcher still indexes.
    reindex_batch(&root, &cache, &batch, &live_gen());
    assert!(cache.read().unwrap().content_hash("a.md").is_some());
}

#[test]
fn stale_watcher_does_not_revive_into_new_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    std::fs::write(root.join("a.md"), "ours").unwrap();
    let cache = RwLock::new(MetadataCache::build(&root).unwrap());
    let before = cache
        .read()
        .unwrap()
        .content_hash("a.md")
        .map(str::to_owned);
    std::fs::write(root.join("a.md"), "someone else's longer text").unwrap();
    let batch = vec![("modified", "a.md".to_string())];
    let mut emit = Vec::new();
    revive_external_edits(&root, &cache, &batch, &mut emit, &stale_gen());
    assert!(emit.is_empty());
    assert_eq!(
        cache
            .read()
            .unwrap()
            .content_hash("a.md")
            .map(str::to_owned),
        before
    );
}
