//! Unsaved per-vault config edits (`set_vault_config` calls not yet flushed).
//!
//! The frontend debounces `save_vault_config` by 1s. If a synced/external
//! `.jasper/app.json` edit lands inside that window, the watcher reloads the
//! config from disk. Without this overlay the reload drops the pending edit
//! from memory and the debounced flush then writes the stale disk value back,
//! silently reverting the user's change. Per key, the local unsaved edit wins;
//! every other key adopts the disk version.
//!
//! Lock order: `active_vault_config` BEFORE `pending_vault_config`, everywhere.

use serde_json::{Map, Value};

/// Re-apply unsaved local edits on top of a freshly loaded disk config, then
/// re-validate (pending values were validated when set, but the merged map is
/// what reaches `split_save` and the frontend).
pub fn overlay(disk: &mut Map<String, Value>, pending: &Map<String, Value>) {
    for (k, v) in pending {
        disk.insert(k.clone(), v.clone());
    }
    crate::vault_config::validate_config(disk);
}

/// After a successful flush of `snapshot`, drop the pending entries that
/// snapshot persisted. An entry whose value changed after the snapshot was
/// taken (a `set_vault_config` racing the flush) stays pending.
pub fn clear_flushed(pending: &mut Map<String, Value>, snapshot: &Map<String, Value>) {
    pending.retain(|k, v| snapshot.get(k) != Some(v));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    #[test]
    fn overlay_keeps_unsaved_edit_and_adopts_other_disk_keys() {
        let mut disk = map(json!({"font_size": 14, "spellcheck": false}));
        let pending = map(json!({"font_size": 20}));
        overlay(&mut disk, &pending);
        assert_eq!(disk["font_size"], json!(20));
        assert_eq!(disk["spellcheck"], json!(false));
    }

    #[test]
    fn overlay_revalidates_merged_map() {
        let mut disk = map(json!({}));
        let pending = map(json!({"font_size": 9999}));
        overlay(&mut disk, &pending);
        assert_ne!(disk["font_size"], json!(9999));
    }

    #[test]
    fn clear_flushed_keeps_edits_made_after_snapshot() {
        let snapshot = map(json!({"font_size": 20, "spellcheck": true}));
        let mut pending = map(json!({"font_size": 22, "spellcheck": true}));
        clear_flushed(&mut pending, &snapshot);
        assert_eq!(pending, map(json!({"font_size": 22})));
    }
}
