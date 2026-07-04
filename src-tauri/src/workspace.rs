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
    },
    Leaf {
        id: String,
        #[serde(default)]
        tabs: Vec<WorkspaceTab>,
        #[serde(default, rename = "activeTabId")]
        active_tab_id: Option<String>,
    },
}

/// Left sidebar persistence mirror (collapsed/expanded). The sidebar itself
/// isn't part of the split tree yet (TODO EH-0013 defers that fold-in); this
/// just carries today's `leftPanelOpen` boolean through save/load.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SidebarState {
    #[serde(default)]
    pub collapsed: bool,
}

/// The full persisted workspace document (`.jasper/workspace.json`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WorkspaceState {
    pub root: WorkspaceNode,
    #[serde(rename = "activeLeafId")]
    pub active_leaf_id: Option<String>,
    #[serde(default, rename = "leftSidebar")]
    pub left_sidebar: SidebarState,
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
            },
            active_leaf_id: Some("leaf-1".to_owned()),
            left_sidebar: SidebarState::default(),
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
    let raw = std::fs::read_to_string(&path)?;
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

// ── Tests ───────────────────────────────────────────────
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_dir(tag: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "jasper_ws_{tag}_{}_{}_{}",
            std::process::id(),
            uniq,
            n
        ))
    }

    fn write_raw(root: &Path, json: &str) {
        let path = workspace_path(root);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, json).unwrap();
    }

    fn two_leaf_split() -> WorkspaceState {
        WorkspaceState {
            root: WorkspaceNode::Split {
                id: "split-1".to_owned(),
                direction: SplitDirection::Horizontal,
                children: vec![
                    WorkspaceNode::Leaf {
                        id: "leaf-a".to_owned(),
                        tabs: vec![WorkspaceTab {
                            id: "tab-a".to_owned(),
                            title: "Notes".to_owned(),
                            tab_type: "md".to_owned(),
                            path: Some("Notes.md".to_owned()),
                            pinned: false,
                        }],
                        active_tab_id: Some("tab-a".to_owned()),
                    },
                    WorkspaceNode::Leaf {
                        id: "leaf-b".to_owned(),
                        tabs: vec![WorkspaceTab {
                            id: "tab-b".to_owned(),
                            title: "New tab".to_owned(),
                            tab_type: "empty".to_owned(),
                            path: None,
                            pinned: true,
                        }],
                        active_tab_id: Some("tab-b".to_owned()),
                    },
                ],
                sizes: vec![50.0, 50.0],
            },
            active_leaf_id: Some("leaf-b".to_owned()),
            left_sidebar: SidebarState { collapsed: true },
        }
    }

    #[test]
    fn load_on_fresh_vault_yields_default_tree() {
        let dir = unique_dir("fresh");
        std::fs::create_dir_all(&dir).unwrap();
        let loaded = load(&dir).unwrap();
        assert_eq!(loaded, WorkspaceState::default_tree());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_creates_jasper_dir_when_absent() {
        let dir = unique_dir("mkdir");
        std::fs::create_dir_all(&dir).unwrap();
        save(&dir, &WorkspaceState::default_tree()).unwrap();
        assert!(workspace_path(&dir).exists());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn save_then_load_round_trips_a_split_tree() {
        let dir = unique_dir("roundtrip");
        std::fs::create_dir_all(&dir).unwrap();
        let original = two_leaf_split();
        save(&dir, &original).unwrap();
        let loaded = load(&dir).unwrap();
        assert_eq!(loaded, original);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_treats_corrupt_json_as_default() {
        let dir = unique_dir("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        write_raw(&dir, "{ not valid json ][");
        let loaded = load(&dir).unwrap();
        assert_eq!(loaded, WorkspaceState::default_tree());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn load_treats_wrong_shape_as_default() {
        let dir = unique_dir("wrongshape");
        std::fs::create_dir_all(&dir).unwrap();
        write_raw(&dir, r#"{"foo":"bar"}"#);
        let loaded = load(&dir).unwrap();
        assert_eq!(loaded, WorkspaceState::default_tree());
        std::fs::remove_dir_all(&dir).ok();

        let dir2 = unique_dir("wrongshape2");
        std::fs::create_dir_all(&dir2).unwrap();
        write_raw(&dir2, "[1,2,3]");
        let loaded2 = load(&dir2).unwrap();
        assert_eq!(loaded2, WorkspaceState::default_tree());
        std::fs::remove_dir_all(&dir2).ok();
    }

    #[test]
    fn from_value_tolerates_frontend_shape() {
        let v: Value = serde_json::to_value(two_leaf_split()).unwrap();
        let parsed = from_value(v);
        assert_eq!(parsed, two_leaf_split());
    }

    #[test]
    fn from_value_falls_back_to_default_on_garbage() {
        let garbage = serde_json::json!({"totally": "wrong"});
        assert_eq!(from_value(garbage), WorkspaceState::default_tree());
    }

    #[test]
    fn to_value_round_trips_through_from_value() {
        let state = two_leaf_split();
        let v = to_value(&state);
        let back = from_value(v);
        assert_eq!(back, state);
    }
}
