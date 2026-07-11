use serde::Serialize;

use crate::VaultEntry;

/// One registry entry surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultRegistryView {
    pub id: String,
    pub path: String,
    pub ts: u64,
    pub open: bool,
}

impl From<(&String, &VaultEntry)> for VaultRegistryView {
    fn from((id, e): (&String, &VaultEntry)) -> Self {
        VaultRegistryView {
            id: id.clone(),
            path: e.path.clone(),
            ts: e.ts,
            open: e.open,
        }
    }
}

/// Result of [`add_vault`]: the (possibly dedup-resolved) id and its path.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AddVaultResult {
    pub id: String,
    pub path: String,
}
