//! Per-vault `.jasper/types.json` — the frontmatter property-type registry.
//!
//! Faithful to EH-0015/EH-0008 evidence (Obsidian's `MetadataTypeManager`,
//! see EH-0008 bite-1 notes for the exact trace). Unlike
//! [`crate::vault_config`], `types.json` is **not** a flat key set that
//! partitions across `appearance.json`/`app.json` — it is its own
//! single-file envelope with no merge partner:
//!
//! ```json
//! { "types": { "<PropertyName>": "<widgetType>" } }
//! ```
//!
//! - Property names keep their original case on disk; Obsidian looks them up
//!   case-insensitively, but this module preserves whatever case is stored
//!   and leaves case-folding to the (not-yet-built) consumer.
//! - Widget-type values are open strings (no closed enum, no validation on
//!   load) — Obsidian's own loader performs none either.
//!
//! No keys move out of `app.json`: none of its current keys (`accent_color`,
//! `font_size`, `delete_mode`, `attachment_*`) belong in this registry, so
//! there is nothing to route away from `vault_config`'s split-save.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

const TYPES_STEM: &str = "types";
/// Envelope key wrapping the property->widget map on disk.
const TYPES_KEY: &str = "types";

/// `<vault>/.jasper/types.json`. `root` must already be canonical.
pub fn types_config_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{TYPES_STEM}.json"))
}

/// Load the property->widget map from `.jasper/types.json`. Returns an empty
/// map if the file is absent, is not a JSON object, or its `"types"` field is
/// absent/non-object — a corrupt or hostile (synced-vault) file can never
/// brick vault open; it just yields an empty registry.
pub fn load(root: &Path) -> Result<Map<String, Value>, SettingsError> {
    let path = types_config_path(root);
    if !path.exists() {
        return Ok(Map::new());
    }
    let raw = crate::config::read_capped_json(&path)?;
    let value: Value = serde_json::from_str(&raw)?;
    let Value::Object(mut envelope) = value else {
        return Ok(Map::new());
    };
    match envelope.remove(TYPES_KEY) {
        Some(Value::Object(types)) => Ok(sanitize(types)),
        _ => Ok(Map::new()),
    }
}

// Bounds for untrusted (synced) types.json content.
const MAX_PROPERTY_LEN: usize = 256;
const MAX_TYPE_LEN: usize = 32;
const MAX_ENTRIES: usize = 4096;

/// Keep only `property -> widget-type` string pairs that are non-empty, free
/// of control characters, and bounded. Unknown-but-sane type names pass
/// through (forward-compat with newer Obsidian types); dropping them would
/// erase them from disk on the next save.
pub(crate) fn sanitize(types: Map<String, Value>) -> Map<String, Value> {
    let sane = |s: &str, max: usize| {
        !s.is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
    };
    types
        .into_iter()
        .filter(|(k, v)| {
            sane(k, MAX_PROPERTY_LEN) && v.as_str().is_some_and(|t| sane(t, MAX_TYPE_LEN))
        })
        .take(MAX_ENTRIES)
        .collect()
}

/// Atomically write the property->widget map to `.jasper/types.json`,
/// wrapped in the `{ "types": {...} }` envelope. Creates `.jasper/` if
/// absent.
pub fn save(root: &Path, types: &Map<String, Value>) -> Result<(), SettingsError> {
    let path = types_config_path(root);
    let mut envelope = Map::new();
    envelope.insert(TYPES_KEY.to_owned(), Value::Object(types.clone()));
    let json = serde_json::to_string_pretty(&envelope)?;
    atomic_write_json(&path, &json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_drops_malformed_entries_keeps_unknown_type_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();
        let long = "x".repeat(MAX_TYPE_LEN + 1);
        std::fs::write(
            types_config_path(dir.path()),
            format!(
                r#"{{"types":{{"due":"date","rating":"stars","n":5,"bad":"da\u0000te","long":"{long}","":"text"}}}}"#
            ),
        )
        .unwrap();
        let m = load(dir.path()).unwrap();
        assert_eq!(m.get("due"), Some(&Value::from("date")));
        assert_eq!(m.get("rating"), Some(&Value::from("stars")));
        assert_eq!(m.len(), 2, "{m:?}");
    }

    #[test]
    fn load_missing_file_yields_empty_map() {
        let dir = tempfile::tempdir().unwrap();
        let types = load(dir.path()).unwrap();
        assert!(types.is_empty());
    }

    #[test]
    fn round_trips_property_widget_map() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();

        let mut types = Map::new();
        types.insert("Author".to_owned(), Value::String("text".to_owned()));
        types.insert("Due Date".to_owned(), Value::String("date".to_owned()));
        save(dir.path(), &types).unwrap();

        let loaded = load(dir.path()).unwrap();
        assert_eq!(loaded, types);
    }

    #[test]
    fn load_tolerates_missing_types_key() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();
        std::fs::write(types_config_path(dir.path()), "{}").unwrap();

        let types = load(dir.path()).unwrap();
        assert!(types.is_empty());
    }

    #[test]
    fn load_tolerates_non_object_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(VAULT_CONFIG_DIR)).unwrap();
        std::fs::write(types_config_path(dir.path()), "[1,2,3]").unwrap();

        let types = load(dir.path()).unwrap();
        assert!(types.is_empty());
    }
}
