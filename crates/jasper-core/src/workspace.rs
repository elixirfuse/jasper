//! Per-vault `.jasper/workspace.json` schema types and pure serialization helpers.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Per-vault config directory name under `<vault>/`.
pub const VAULT_CONFIG_DIR: &str = ".jasper";

/// File stem under `.jasper/`.
const WORKSPACE_STEM: &str = "workspace";

/// `<vault>/.jasper/workspace.json`. `root` must already be canonical.
pub fn workspace_path(root: &Path) -> PathBuf {
    root.join(VAULT_CONFIG_DIR)
        .join(format!("{WORKSPACE_STEM}.json"))
}

/// One split direction. `Horizontal` = side-by-side children ("Split right");
/// `Vertical` = stacked children ("Split down").
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SplitDirection {
    Horizontal,
    Vertical,
}

/// A tab within a leaf (pane).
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
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A node in the workspace split-tree: either a `Split` or a `Leaf`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceNode {
    Split {
        id: String,
        direction: SplitDirection,
        children: Vec<WorkspaceNode>,
        #[serde(deserialize_with = "lenient_sizes")]
        sizes: Vec<f32>,
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
    Leaf {
        id: String,
        #[serde(default)]
        tabs: Vec<WorkspaceTab>,
        #[serde(default, rename = "activeTabId")]
        active_tab_id: Option<String>,
        #[serde(flatten)]
        extra: serde_json::Map<String, serde_json::Value>,
    },
}

/// Split sizes where a `null` or non-finite entry (a NaN from the webview
/// arrives as `null`) becomes the mean of the valid ones, or `1.0` if none
/// is valid. Failing here would reset the whole saved layout.
fn lenient_sizes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<f32>, D::Error> {
    let raw: Vec<Option<f32>> = Deserialize::deserialize(d)?;
    let valid: Vec<f32> = raw
        .iter()
        .flatten()
        .copied()
        .filter(|x| x.is_finite())
        .collect();
    let fill = if valid.is_empty() {
        1.0
    } else {
        valid.iter().sum::<f32>() / valid.len() as f32
    };
    Ok(raw
        .into_iter()
        .map(|x| x.filter(|v| v.is_finite()).unwrap_or(fill))
        .collect())
}

/// Sidebar persistence mirror (collapsed/expanded).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct SidebarState {
    #[serde(default)]
    pub collapsed: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

/// A detached, OS-level floating window.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FloatingWindow {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default)]
    pub maximized: bool,
    pub tree: WorkspaceNode,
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
    #[serde(default = "right_sidebar_default", rename = "rightSidebar")]
    pub right_sidebar: SidebarState,
    #[serde(default, rename = "floatingWindows")]
    pub floating_windows: Vec<FloatingWindow>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn right_sidebar_default() -> SidebarState {
    SidebarState {
        collapsed: true,
        extra: serde_json::Map::new(),
    }
}

impl WorkspaceState {
    /// A single fresh empty leaf — the safe fallback for new/corrupt workspaces.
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
            right_sidebar: SidebarState {
                collapsed: true,
                extra: serde_json::Map::new(),
            },
            floating_windows: Vec::new(),
            extra: serde_json::Map::new(),
        }
    }
}

/// Tolerant deserialization from a `serde_json::Value`.
pub fn from_value(v: Value) -> WorkspaceState {
    serde_json::from_value(v).unwrap_or_else(|_| WorkspaceState::default_tree())
}

/// Serialize a [`WorkspaceState`] into a `serde_json::Value`.
pub fn to_value(state: &WorkspaceState) -> Value {
    serde_json::to_value(state)
        .unwrap_or_else(|_| serde_json::to_value(WorkspaceState::default_tree()).unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A NaN size reaches us as `null` (JSON has no NaN). One bad size must
    /// not replace the whole saved layout with the default tree.
    #[test]
    fn null_split_size_keeps_the_layout() {
        let v = json!({
            "root": {
                "kind": "split", "id": "s1", "direction": "horizontal",
                "sizes": [null, 60.0],
                "children": [
                    {"kind": "leaf", "id": "a"},
                    {"kind": "leaf", "id": "b"}
                ]
            },
            "activeLeafId": "a"
        });
        let state = from_value(v);
        match state.root {
            WorkspaceNode::Split {
                sizes, children, ..
            } => {
                assert_eq!(children.len(), 2);
                assert_eq!(sizes, vec![60.0, 60.0]);
            }
            other => panic!("layout was reset: {other:?}"),
        }
    }
}
