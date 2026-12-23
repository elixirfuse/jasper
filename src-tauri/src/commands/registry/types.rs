use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::VaultEntry;

/// How [`create_vault`] handles an existing directory at `<parent>/<name>`.
#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CreateVaultMode {
    /// Fail with `AlreadyExists` if anything exists at the target path (default).
    #[default]
    Strict,
    /// Open/register an existing directory in place (seeding `Welcome.md` only
    /// when the directory is empty).
    UseExisting,
    /// Move an existing directory to the OS Trash, then create a fresh vault.
    Overwrite,
}

/// Inspection summary for `<parent>/<name>` returned by [`inspect_vault_target`].
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultTargetInfo {
    pub exists: bool,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub is_empty: bool,
    pub entry_count: usize,
    pub has_jasper: bool,
    pub has_obsidian: bool,
    pub already_registered: bool,
    pub nested_conflict: bool,
    pub target_path: String,
}

/// One registry entry surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultRegistryView {
    pub id: String,
    pub path: String,
    pub ts: u64,
    pub open: bool,
    /// Temporary "open file from outside the vault" entry (see
    /// [`VaultEntry::temporary`]); lets the vault manager label it.
    pub temporary: bool,
    /// Open in the calling window. `open` also covers the other windows.
    pub here: bool,
}

/// The whole registry as the window showing `active_id` sees it.
pub(crate) fn registry_view(
    vaults: &BTreeMap<String, VaultEntry>,
    active_id: Option<&str>,
) -> Vec<VaultRegistryView> {
    vaults
        .iter()
        .map(|(id, e)| VaultRegistryView {
            id: id.clone(),
            path: e.path.clone(),
            ts: e.ts,
            open: e.open,
            temporary: e.temporary,
            here: active_id == Some(id.as_str()),
        })
        .collect()
}

/// Result of [`add_vault`]: the (possibly dedup-resolved) id and its path.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AddVaultResult {
    pub id: String,
    pub path: String,
}
