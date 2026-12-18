pub use jasper_core::vault_io::{
    collect_canvas_files, collect_indexable_files, collect_md_files, probe_case_insensitive,
    read_file_at, read_file_binary_at, read_tree, read_tree_sorted, read_tree_under, stat_at,
    TreeSort,
};

use serde::Serialize;
use std::path::{Component, Path};
use std::time::UNIX_EPOCH;

use crate::security::{resolve_dir_in_vault, resolve_in_vault};
use jasper_core::security::VaultError;

/// Most entries one [`list_dir_at`] call reads. A synced or generated folder
/// can hold far more; the plugin adapter's `list()` gets a partial answer
/// (`truncated`) instead of an unbounded IPC payload.
pub const MAX_DIR_ENTRIES: usize = 10_000;

/// One entry of a folder listing: its name (not a path) and what it is.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DirEntryInfo {
    pub name: String,
    /// `"file"` or `"folder"`, of the link's target for an in-vault link.
    pub kind: &'static str,
    pub size: u64,
    pub mtime_ms: u128,
}

/// The entries of one folder, sorted by name.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DirListing {
    pub entries: Vec<DirEntryInfo>,
    /// The folder held more than [`MAX_DIR_ENTRIES`] entries.
    pub truncated: bool,
}

/// List ONE vault folder, dot-folders included (the plugin adapter's
/// `list()`: plugins keep their data under `.jasper/...`). `""` is the root.
///
/// The folder goes through `resolve_dir_in_vault` like every read. Each entry
/// is checked with `resolve_in_vault` too and left out when it would be
/// refused on its own: a link out of the vault, a link into a dot-folder from
/// a visible one, a name no other command accepts. So listing never names
/// something a read of that name would not reach. Non-UTF-8 names are left
/// out (they could not be sent back as a path).
pub fn list_dir_at(root: &Path, rel: &str) -> Result<DirListing, VaultError> {
    list_dir_capped(root, rel, MAX_DIR_ENTRIES)
}

fn list_dir_capped(root: &Path, rel: &str, cap: usize) -> Result<DirListing, VaultError> {
    let dir = resolve_dir_in_vault(root, rel)?;
    let meta = std::fs::metadata(&dir).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    if !meta.is_dir() {
        return Err(VaultError::InvalidPath(format!("not a folder: {rel}")));
    }
    // Children are named under the caller's path, not the canonical one, so
    // their containment check follows the same route a later read takes.
    let prefix: Vec<&str> = Path::new(rel)
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect();
    let prefix = prefix.join("/");
    let mut entries = Vec::new();
    let mut truncated = false;
    for (seen, entry) in std::fs::read_dir(&dir)?.enumerate() {
        if seen >= cap {
            truncated = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let child = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let Ok(abs) = resolve_in_vault(root, &child) else {
            continue;
        };
        // Follows an in-vault link; a dangling one is left out.
        let Ok(m) = std::fs::metadata(&abs) else {
            continue;
        };
        entries.push(DirEntryInfo {
            name,
            kind: if m.is_dir() { "folder" } else { "file" },
            size: m.len(),
            mtime_ms: m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0),
        });
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(DirListing { entries, truncated })
}

#[cfg(test)]
#[path = "read_tests.rs"]
mod tests;
