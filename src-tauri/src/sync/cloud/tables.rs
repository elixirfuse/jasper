//! Device index and state tables: the two small JSON documents a device
//! writes about itself. A device's table says "my newest version of each
//! path is `<id>`"; other devices read it to reconstruct what a sync server
//! would otherwise tell them. Both documents come back from remotes, so both
//! are capped and validated on the way in.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::keys::is_syncable;
use super::object::{is_hash, ObjectError, MAX_DEVICE_NAME};
use super::ulid;

pub const MAX_TABLE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_TABLE_ENTRIES: usize = 200_000;
/// Devices beyond this are ignored rather than trusted.
pub const MAX_DEVICES: usize = 64;
pub const MAX_LABEL: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableEntry {
    /// ULID of the newest version object this device wrote for the path.
    pub id: String,
    /// SHA-256 hex of that version's content; empty for a tombstone.
    #[serde(default)]
    pub hash: String,
    /// The file's modification time as of that version.
    #[serde(default)]
    pub mtime: u64,
    #[serde(default)]
    pub deleted: bool,
}

pub type Table = BTreeMap<String, TableEntry>;

pub fn encode_table(table: &Table) -> Vec<u8> {
    serde_json::to_vec(table).expect("Table always serializes")
}

pub fn decode_table(bytes: &[u8]) -> Result<Table, ObjectError> {
    if bytes.len() > MAX_TABLE_BYTES {
        return Err(ObjectError::TooLarge(bytes.len(), MAX_TABLE_BYTES));
    }
    let table: Table =
        serde_json::from_slice(bytes).map_err(|e| ObjectError::BadHeader(e.to_string()))?;
    if table.len() > MAX_TABLE_ENTRIES {
        return Err(ObjectError::BadHeader(format!("{} entries", table.len())));
    }
    for (path, entry) in &table {
        if !is_syncable(path) {
            return Err(ObjectError::NotSyncablePath(path.clone()));
        }
        if !ulid::is_valid(&entry.id) {
            return Err(ObjectError::BadHeader(format!("bad version id for {path}")));
        }
        let hash_ok = if entry.deleted {
            entry.hash.is_empty()
        } else {
            is_hash(&entry.hash)
        };
        if !hash_ok {
            return Err(ObjectError::BadHeader(format!("bad hash for {path}")));
        }
    }
    Ok(table)
}

/// `jasper-sync/devices/<deviceId>.json`: who this device is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceIndex {
    /// Display name chosen by the user ("Work laptop").
    pub device: String,
    /// Vault folder name, so a new device can recognise the remote.
    pub label: String,
    /// ULID of the moment the device joined this remote.
    pub created: String,
    /// Jasper version that wrote the index, for debugging.
    #[serde(default)]
    pub app: String,
}

pub fn encode_index(index: &DeviceIndex) -> Vec<u8> {
    serde_json::to_vec(index).expect("DeviceIndex always serializes")
}

pub fn decode_index(bytes: &[u8]) -> Result<DeviceIndex, ObjectError> {
    if bytes.len() > super::object::MAX_HEADER_BYTES {
        return Err(ObjectError::TooLarge(
            bytes.len(),
            super::object::MAX_HEADER_BYTES,
        ));
    }
    let index: DeviceIndex =
        serde_json::from_slice(bytes).map_err(|e| ObjectError::BadHeader(e.to_string()))?;
    if index.device.is_empty()
        || index.device.encode_utf16().count() > MAX_DEVICE_NAME
        || index.label.encode_utf16().count() > MAX_LABEL
        || !ulid::is_valid(&index.created)
    {
        return Err(ObjectError::BadHeader("invalid device index".into()));
    }
    Ok(index)
}

#[cfg(test)]
#[path = "tables_tests.rs"]
mod tests;
