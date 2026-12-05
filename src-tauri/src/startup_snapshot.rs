//! Per-device startup snapshot: just enough to paint workspace chrome (top-level
//! file tree + the tab/pane layout) BEFORE `open_vault` returns.
//!
//! Stored at `<app_local_data_dir>/startup/<vaultId>.json`: per-device cache,
//! never inside the (synced) vault, rewritten on every vault open and every
//! workspace save. It is still treated as untrusted on load: another process or
//! a corrupted disk can write anything there. [`parse`] enforces a size cap, a
//! schema version, strict typing (`deny_unknown_fields`), count caps and
//! name/path shape checks, and the whole snapshot is rejected on any violation
//! (the frontend then boots exactly as before, without a pre-paint).
//!
//! Only names and layout are stored, never note contents.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

use crate::workspace::{WorkspaceNode, WorkspaceState};
use crate::FileNode;

pub const SNAPSHOT_VERSION: u32 = 1;
/// Hard cap on the snapshot file. A top-level listing plus a tab layout is a
/// few KB; anything near this is not a snapshot we wrote.
pub const MAX_SNAPSHOT_BYTES: u64 = 256 * 1024;
/// Top-level entries kept. Folders sort first in `read_tree`, so a huge flat
/// vault still paints its folders; the real tree replaces this anyway.
pub const MAX_TREE_NODES: usize = 500;
/// Tabs + panes across the whole layout (main tree only).
pub const MAX_LAYOUT_NODES: usize = 1000;
const MAX_NAME_CHARS: usize = 255;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SnapshotNode {
    pub kind: String,
    pub name: String,
    pub rel_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StartupSnapshot {
    pub v: u32,
    pub tree: Vec<SnapshotNode>,
    pub workspace: WorkspaceState,
}

#[derive(Debug, PartialEq)]
pub enum SnapshotError {
    TooLarge,
    Malformed(String),
    Invalid(&'static str),
}

/// Registry ids are 16 hex chars today; accept a slightly wider safe alphabet
/// for older ids, but never anything that could form a path (`/`, `.`, `\`).
fn valid_vault_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `<dir>/startup/<vaultId>.json`, or `None` for an id that is not path-safe.
pub fn snapshot_path(dir: &Path, vault_id: &str) -> Option<PathBuf> {
    valid_vault_id(vault_id).then(|| dir.join("startup").join(format!("{vault_id}.json")))
}

/// Build a snapshot from the freshly-read tree and the loaded workspace.
/// Floating windows are dropped: they are re-spawned from the real workspace
/// after open, never from the pre-paint.
pub fn from_parts(tree: &[FileNode], workspace: &WorkspaceState) -> StartupSnapshot {
    let tree = tree
        .iter()
        .filter(|n| n.depth == 0)
        .take(MAX_TREE_NODES)
        .map(|n| SnapshotNode {
            kind: n.kind.to_owned(),
            name: n.name.clone(),
            rel_path: n.rel_path.clone(),
        })
        .collect();
    let mut workspace = workspace.clone();
    workspace.floating_windows.clear();
    StartupSnapshot {
        v: SNAPSHOT_VERSION,
        tree,
        workspace,
    }
}

fn bad_text(s: &str) -> bool {
    s.is_empty() || s.chars().count() > MAX_NAME_CHARS || s.chars().any(char::is_control)
}

fn validate_node(n: &SnapshotNode) -> Result<(), SnapshotError> {
    if n.kind != "file" && n.kind != "folder" {
        return Err(SnapshotError::Invalid("node kind"));
    }
    if bad_text(&n.name) || n.name.contains(['/', '\\']) || n.name == "." || n.name == ".." {
        return Err(SnapshotError::Invalid("node name"));
    }
    // Top-level only: the path IS the name. Rules out `..`, absolute paths and
    // separators in one check.
    if n.rel_path != n.name {
        return Err(SnapshotError::Invalid("node path"));
    }
    Ok(())
}

/// Count panes + tabs; `None` once the cap is exceeded.
fn layout_size(node: &WorkspaceNode, budget: &mut usize) -> Option<()> {
    *budget = budget.checked_sub(1)?;
    match node {
        WorkspaceNode::Split { children, .. } => {
            for c in children {
                layout_size(c, budget)?;
            }
        }
        WorkspaceNode::Leaf { tabs, .. } => {
            *budget = budget.checked_sub(tabs.len())?;
        }
    }
    Some(())
}

/// Validate an in-memory snapshot (used on load and before save).
pub fn validate(s: &StartupSnapshot) -> Result<(), SnapshotError> {
    if s.v != SNAPSHOT_VERSION {
        return Err(SnapshotError::Invalid("version"));
    }
    if s.tree.len() > MAX_TREE_NODES {
        return Err(SnapshotError::Invalid("tree too large"));
    }
    s.tree.iter().try_for_each(validate_node)?;
    let mut budget = MAX_LAYOUT_NODES;
    layout_size(&s.workspace.root, &mut budget)
        .ok_or(SnapshotError::Invalid("layout too large"))?;
    if !s.workspace.floating_windows.is_empty() {
        return Err(SnapshotError::Invalid("floating windows"));
    }
    Ok(())
}

/// Parse + validate raw file contents. Strict: any deviation rejects it whole.
pub fn parse(raw: &str) -> Result<StartupSnapshot, SnapshotError> {
    if raw.len() as u64 > MAX_SNAPSHOT_BYTES {
        return Err(SnapshotError::TooLarge);
    }
    let snap: StartupSnapshot =
        serde_json::from_str(raw).map_err(|e| SnapshotError::Malformed(e.to_string()))?;
    validate(&snap)?;
    Ok(snap)
}

/// Load the snapshot for `vault_id` from `dir`. Missing, oversize (checked by
/// stat BEFORE reading) or invalid all yield `None`.
pub fn load(dir: &Path, vault_id: &str) -> Option<StartupSnapshot> {
    let path = snapshot_path(dir, vault_id)?;
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_SNAPSHOT_BYTES {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    match parse(&raw) {
        Ok(s) => Some(s),
        Err(e) => {
            eprintln!("[startup-snapshot] rejected {vault_id}: {e:?}");
            None
        }
    }
}

/// Atomically write `snap` for `vault_id` under `dir`. A snapshot that would
/// not pass [`validate`] / the size cap on load is not written at all.
pub fn save(dir: &Path, vault_id: &str, snap: &StartupSnapshot) -> Result<(), String> {
    let path = snapshot_path(dir, vault_id).ok_or("invalid vault id")?;
    validate(snap).map_err(|e| format!("{e:?}"))?;
    let json = serde_json::to_string(snap).map_err(|e| e.to_string())?;
    if json.len() as u64 > MAX_SNAPSHOT_BYTES {
        return Err("snapshot too large".into());
    }
    crate::config::atomic_write_json(&path, &json).map_err(|e| e.to_string())
}

/// Remove a vault's snapshot (vault removed / pruned). Missing is a no-op.
pub fn delete(dir: &Path, vault_id: &str) {
    if let Some(path) = snapshot_path(dir, vault_id) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(test)]
#[path = "startup_snapshot_tests.rs"]
mod tests;
