//! Per-vault `.jasper/workspace.json` — split-tree pane/tab layout persistence.
//!
//! Schema types live in [`jasper_core::workspace`] so a second frontend can
//! share the exact `.jasper/workspace.json` contract. `crates/jasper-gpu` does
//! not read or write workspace.json yet; this backend + `workspace.js` are the
//! only consumers today.

use std::path::Path;

pub use jasper_core::workspace::{
    from_value, to_value, workspace_path, FloatingWindow, SidebarState, SplitDirection,
    WorkspaceNode, WorkspaceState, WorkspaceTab,
};

use crate::config::{atomic_write_json, SettingsError};

/// Load `.jasper/workspace.json`. Missing file, corrupt JSON, or a
/// wrong-shaped-but-valid JSON document all yield [`WorkspaceState::default_tree`]
/// rather than an error — a saved layout is never worth bricking vault open over.
pub fn load(root: &Path) -> Result<WorkspaceState, SettingsError> {
    let path = workspace_path(root);
    if !path.exists() {
        return Ok(WorkspaceState::default_tree());
    }
    let raw = crate::config::read_capped_json(&path)?;
    Ok(
        serde_json::from_str::<WorkspaceState>(&raw).unwrap_or_else(|_| {
            // Valid JSON of a shape this version does not know (a newer
            // Jasper on another device): the next save must keep it.
            crate::config::note_load(&path, false);
            WorkspaceState::default_tree()
        }),
    )
}

/// Atomic-write the full workspace document to `.jasper/workspace.json`.
/// Creates `.jasper/` if absent.
pub fn save(root: &Path, state: &WorkspaceState) -> Result<(), SettingsError> {
    let path = workspace_path(root);
    let json = serde_json::to_string_pretty(state)?;
    atomic_write_json(&path, &json)
}
