use super::types::SyncItem;
use std::collections::HashMap;

/// Reconcile local and remote sync items into a merged view. For each path
/// that changed on both sides, the remote version wins (last-write-wins
/// with server-assigned version ordering). For paths that changed only on
/// one side, that side's change is accepted.
///
/// Returns `(accepted_locally, conflicts)` where:
/// - `accepted_locally` are remote items that should be written to disk
/// - `conflicts` are paths that changed on both sides and need user
///   resolution (for now, remote wins — a future 3-way merge can improve)
pub fn reconcile(
    local_items: &[SyncItem],
    remote_items: &[SyncItem],
) -> (Vec<SyncItem>, Vec<String>) {
    let mut remote_by_path: HashMap<&str, &SyncItem> = HashMap::new();
    for item in remote_items {
        remote_by_path.insert(&item.path, item);
    }

    let mut accepted: Vec<SyncItem> = Vec::new();
    let mut conflicts: Vec<String> = Vec::new();

    for remote in remote_items {
        let local = local_items.iter().find(|l| l.path == remote.path);
        if let Some(_local) = local {
            // Both sides changed — conflict.
            conflicts.push(remote.path.clone());
            // Remote wins (last-write-wins fallback).
            accepted.push(remote.clone());
        } else {
            // Remote-only change — accept.
            accepted.push(remote.clone());
        }
    }

    // Local-only changes are already on disk; they'll be pushed on the
    // next sync cycle.

    (accepted, conflicts)
}

// ── 3-way merge (using diffy) ───────────────────────────────────────

/// Result of a 3-way merge on one file.
#[derive(Debug, Clone, PartialEq)]
pub enum MergeResult {
    /// Merge succeeded without conflicts — the merged text is the resolved
    /// content.
    Clean(String),
    /// Merge produced conflicts that need user resolution. The text
    /// includes `<<<<<<<` / `=======` / `>>>>>>>` conflict markers.
    Conflict(String),
}

/// Perform a 3-way merge of a single file: `base` is the common ancestor,
/// `local` is our version, `remote` is the server's version. Uses `diffy`
/// to merge the two diffs (base→local and base→remote). If both sides
/// changed the same region, the result includes conflict markers.
pub fn merge_three_way(base: &str, local: &str, remote: &str) -> MergeResult {
    match diffy::merge(base, local, remote) {
        Ok(merged_text) => {
            // Check if the result has conflict markers.
            if merged_text.contains("<<<<<<<") && merged_text.contains("=======") {
                MergeResult::Conflict(merged_text)
            } else {
                MergeResult::Clean(merged_text)
            }
        }
        Err(merged_with_conflicts) => {
            // diffy::merge returns Err(merged_text) when there are
            // conflicts — the merged text already has markers.
            MergeResult::Conflict(merged_with_conflicts)
        }
    }
}
