//! Tauri commands backing the sidebar views: global Properties (vault-wide
//! frontmatter key counts) and persisted Bookmarks (`.jasper/bookmarks.json`).
//! Outline, Outgoing links and Tags are served by existing commands
//! (`get_file_metadata`, `get_file_tags`) plus the live editor buffer.

use crate::session::{OwnerSession, Session};
use serde::Serialize;
use serde_json::Value;

use super::helpers::{jasper_job, with_cache_read, with_root};
use crate::bookmarks::{load_bookmarks, save_bookmarks};
use crate::VaultError;

#[derive(Debug, Serialize)]
pub struct PropertyCountView {
    pub key: String,
    pub count: usize,
}

/// Every frontmatter key in the vault with the number of files using it.
#[tauri::command]
pub async fn get_all_properties(state: Session) -> Result<Vec<PropertyCountView>, VaultError> {
    crate::commands::helpers::blocking(move || {
        with_cache_read(&state, |c| {
            Ok(c.property_counts()
                .into_iter()
                .map(|(key, count)| PropertyCountView { key, count })
                .collect())
        })
    })
    .await
}

/// Sanitized bookmark items (Obsidian `bookmarks.json` `items` array).
#[tauri::command]
pub async fn get_bookmarks(state: Session) -> Result<Vec<Value>, VaultError> {
    crate::commands::helpers::blocking(move || with_root(&state, |root| Ok(load_bookmarks(root))))
        .await
}

/// Persist the full bookmark item list (not a delta). The frontend sends
/// these one at a time (`_serialWrite`), so the last list sent is the one
/// kept.
#[tauri::command]
pub async fn set_bookmarks(state: OwnerSession, items: Vec<Value>) -> Result<(), VaultError> {
    crate::commands::helpers::blocking(move || {
        jasper_job(&state, move |root| {
            save_bookmarks(root, items).map_err(|e| VaultError::Io(e.to_string()))
        })
    })
    .await
}
