//! Per-vault `.jasper/workspace.json` — split-tree pane/tab layout persistence.
//!
//! Backs the frontend workspace split-tree (EH-0013). Unlike `hotkeys.rs`
//! (defaults-in-code, on-disk overrides merged in), there is no meaningful
//! "default layout" to merge against here — the whole document IS the state.
//! `load` therefore parses the full typed struct and falls back to a single
//! fresh empty leaf on ANY error (missing file, corrupt JSON, wrong shape).
//! The stakes of that fallback are low: worst case a vault reopens with one
//! empty pane, identical to a brand-new vault's first open — never a crash,
//! never a lost note (tab `dirty`/`content` are deliberately not part of this
//! struct; only saved files are ever referenced, by path).
//!
//! MUST stay in sync with the frontend tree shape in `src/js/workspace.js`
//! (`serializeWorkspace`/`deserializeWorkspace`) so a save/reload round-trips.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::{atomic_write_json, SettingsError, VAULT_CONFIG_DIR};

/// File stem under `.jasper/`.
const WORKSPACE_STEM: &str = "workspace";

/// `<vault>/.jasper/workspace.json`. `root` must already be canonical.
pub fn workspace_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{WORKSPACE_STEM}.json"))
}

/// One split direction. `Horizontal` = side-by-side children ("Split right");
/// `Vertical` = stacked children ("Split down") — matches the frontend's
/// `createSplit(direction, ...)` meaning.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

/// A tab within a leaf (pane). `tab_type` is a free-form string, not an enum:
/// an unrecognized/future type must round-trip losslessly rather than fail
/// the whole tagged-enum parse of the surrounding [`WorkspaceNode`] — one
/// unknown tab type shouldn't nuke an entire saved layout back to default.
///
/// `dirty`/`content`/`_renderedHtml` are deliberately NOT fields here: they
/// are session-only editor state on the frontend, never persisted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct WorkspaceTab {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub tab_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// Preserve unknown keys through round-trip so a newer frontend's fields
    /// survive a backend save→load cycle (#31).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A node in the workspace split-tree: either a `Split` (container of further
/// nodes) or a `Leaf` (a pane holding a tab group). The root of the tree may
/// itself be a bare `Leaf` — the natural degenerate case for a single pane,
/// and the shape a `Split` collapses to when only one child remains.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceNode {
    Split {
        id: String,
        direction: SplitDirection,
        children: Vec<WorkspaceNode>,
        /// Percentages, len == children.len(). Percentage-based (not pixel)
        /// because the child count changes over the tree's lifetime.
        sizes: Vec<f32>,
        /// Preserve unknown keys through round-trip (#31).
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
    Leaf {
        id: String,
        #[serde(default)]
        tabs: Vec<WorkspaceTab>,
        #[serde(default, rename = "activeTabId")]
        active_tab_id: Option<String>,
        /// Preserve unknown keys through round-trip (#31).
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
}

/// Sidebar persistence mirror (collapsed/expanded). Backs BOTH the left and
/// right sidedocks — `WorkspaceState` carries one `SidebarState` per side
/// (`left_sidebar`, `right_sidebar`). The sidebar itself isn't part of the
/// split tree yet (TODO EH-0013 defers that fold-in); this just carries the
/// per-side open/closed boolean through save/load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SidebarState {
    #[serde(default)]
    pub collapsed: bool,
    /// Preserve unknown keys through round-trip (#31).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A detached, OS-level floating window (multi-window foundation, EH-0001).
/// `tree` is a single-leaf subtree (never a `Split`) — a floating window
/// hosts exactly one pane. Absent from older `workspace.json` documents;
/// `WorkspaceState::floating_windows` defaults to `[]` so those upgrade
/// cleanly with no windows spawned. Pure schema only: no window is actually
/// created/moved by this struct, that's later multi-window dependents' job.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FloatingWindow {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    pub tree: WorkspaceNode,
    /// Preserve unknown keys through round-trip (#31).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// The full persisted workspace document (`.jasper/workspace.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceState {
    pub root: WorkspaceNode,
    #[serde(rename = "activeLeafId")]
    pub active_leaf_id: Option<String>,
    #[serde(default, rename = "leftSidebar")]
    pub left_sidebar: SidebarState,
    /// Right sidedock (EH-0013 §6). A field-specific default of `collapsed:
    /// true` (NOT `SidebarState::default()`, which is `collapsed: false`) keeps
    /// forward-compat AND honours the "existing users see no new panel" intent:
    /// an older `workspace.json` written before this field existed deserialises
    /// fine, defaulting the missing key to collapsed so the dock stays out of
    /// the way. Only an explicit `{"collapsed": false}` opens it.
    #[serde(default = "right_sidebar_default", rename = "rightSidebar")]
    pub right_sidebar: SidebarState,
    /// Detached OS-level windows (EH-0001). Defaults to empty so a
    /// pre-multi-window `workspace.json` upgrades with no floating windows.
    #[serde(default, rename = "floatingWindows")]
    pub floating_windows: Vec<FloatingWindow>,
    /// Preserve unknown top-level keys through round-trip (#31).
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// serde default for [`WorkspaceState::right_sidebar`]: collapsed, so a legacy
/// `workspace.json` with no `rightSidebar` key doesn't pop the new empty dock
/// open on first load after upgrade. `SidebarState::default()` can't be used
/// (it's `collapsed: false`, which `left_sidebar` needs to stay open by default).
fn right_sidebar_default() -> SidebarState {
    SidebarState {
        collapsed: true,
        extra: serde_json::Map::new(),
    }
}

impl WorkspaceState {
    /// A single fresh empty leaf — the safe state for a brand-new vault and
    /// the fallback for a corrupt/unreadable `workspace.json`.
    pub fn default_tree() -> Self {
        WorkspaceState {
            root: WorkspaceNode::Leaf {
                id: "leaf-1".to_owned(),
                tabs: Vec::new(),
                active_tab_id: None,
                extra: serde_json::Map::new(),
            },
            active_leaf_id: Some("leaf-1".to_owned()),
            left_sidebar: SidebarState::default(),
            // Right dock defaults to collapsed: existing users shouldn't see a
            // new empty panel appear on first load after this ships.
            right_sidebar: SidebarState {
                collapsed: true,
                extra: serde_json::Map::new(),
            },
            floating_windows: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }
}

/// Load `.jasper/workspace.json`. Missing file, corrupt JSON, or a
/// wrong-shaped-but-valid JSON document all yield [`WorkspaceState::default_tree`]
/// rather than an error — a saved layout is never worth bricking vault open over.
pub fn load(root: &Path) -> Result<WorkspaceState, SettingsError> {
    let path = workspace_path(root);
    if !path.exists() {
        return Ok(WorkspaceState::default_tree());
    }
    let raw = crate::config::read_capped_json(&path)?;
    Ok(serde_json::from_str::<WorkspaceState>(&raw)
        .unwrap_or_else(|_| WorkspaceState::default_tree()))
}

/// Atomic-write the full workspace document to `.jasper/workspace.json`.
/// Creates `.jasper/` if absent. Unlike `hotkeys::save`, there's no
/// defaults-diffing here — the whole tree is the state, so the whole tree is
/// written.
pub fn save(root: &Path, state: &WorkspaceState) -> Result<(), SettingsError> {
    let path = workspace_path(root);
    let json = serde_json::to_string_pretty(state)?;
    atomic_write_json(&path, &json)
}

/// Convenience used by the `set_workspace` command's deserialization.
/// Tolerates any malformed input by falling back to [`WorkspaceState::default_tree`]
/// (mirrors [`load`]'s own tolerance) rather than rejecting the command.
pub fn from_value(v: Value) -> WorkspaceState {
    serde_json::from_value(v).unwrap_or_else(|_| WorkspaceState::default_tree())
}

/// Inverse of [`from_value`]: render the state as the JSON the frontend
/// expects (`get_workspace` command payload). Pure.
pub fn to_value(state: &WorkspaceState) -> Value {
    serde_json::to_value(state)
        .unwrap_or_else(|_| serde_json::to_value(WorkspaceState::default_tree()).unwrap())
}
