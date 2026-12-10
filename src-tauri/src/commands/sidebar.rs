//! Tauri commands backing the sidebar views: global Properties (vault-wide
//! frontmatter key counts) and persisted Bookmarks (`.jasper/bookmarks.json`).
//! Outline, Outgoing links and Tags are served by existing commands
//! (`get_file_metadata`, `get_file_tags`) plus the live editor buffer.

use crate::session::Session;
use serde::Serialize;
use serde_json::Value;

use super::helpers::{with_cache_read, with_root};
use crate::bookmarks::{load_bookmarks, save_bookmarks};
use crate::VaultError;

#[derive(Debug, Serialize)]
pub struct PropertyCountView {
    pub key: String,
    pub count: usize,
}

/// Every frontmatter key in the vault with the number of files using it.
#[tauri::command]
pub fn get_all_properties(state: Session) -> Result<Vec<PropertyCountView>, VaultError> {
    with_cache_read(&state, |c| {
        Ok(c.property_counts()
            .into_iter()
            .map(|(key, count)| PropertyCountView { key, count })
            .collect())
    })
}

/// Sanitized bookmark items (Obsidian `bookmarks.json` `items` array).
#[tauri::command]
pub fn get_bookmarks(state: Session) -> Result<Vec<Value>, VaultError> {
    with_root(&state, |root| Ok(load_bookmarks(root)))
}

/// Persist the full bookmark item list (not a delta).
#[tauri::command]
pub fn set_bookmarks(state: Session, items: Vec<Value>) -> Result<(), VaultError> {
    with_root(&state, |root| {
        save_bookmarks(root, items).map_err(|e| VaultError::Io(e.to_string()))
    })
}
