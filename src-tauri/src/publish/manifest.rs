//! Published site manifest and source-snapshot storage inside `<output_dir>`.
//!
//! Tracks published files, content hashes, and source snapshots so incremental
//! change detection, Compare with live version, and Use live version all work
//! cleanly offline.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::{atomic_write_json, MAX_VAULT_JSON_SIZE};
use crate::security::{ensure_parent_dirs, resolve_in_vault};
use crate::{atomic_write_bytes, VaultError};

pub const MANIFEST_FILE: &str = ".jasper-publish-manifest.json";
pub const SOURCES_DIR: &str = ".jasper-publish-sources";
const MAX_MANIFEST_BYTES: u64 = 4 * MAX_VAULT_JSON_SIZE; // 4 MB

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishedEntry {
    pub path: String,
    pub sha256: String,
    pub size: u64,
    pub mtime_ms: u64,
    pub output_rel: String,
    pub is_note: bool,
    #[serde(default)]
    pub permalink: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PublishManifest {
    pub version: u32,
    pub site_id: String,
    pub generated_at: u64,
    #[serde(default)]
    pub files: BTreeMap<String, PublishedEntry>,
}

impl PublishManifest {
    pub fn new(site_id: impl Into<String>) -> Self {
        Self {
            version: 1,
            site_id: site_id.into(),
            generated_at: 0,
            files: BTreeMap::new(),
        }
    }
}

pub fn manifest_path(output_dir: &Path) -> PathBuf {
    output_dir.join(MANIFEST_FILE)
}

pub fn sources_root(output_dir: &Path) -> PathBuf {
    output_dir.join(SOURCES_DIR)
}

/// Load `<output_dir>/.jasper-publish-manifest.json`; empty if there is none.
/// One that exists but cannot be used is an error: taken for "nothing published
/// yet", the next publish would save a manifest that has forgotten every other
/// page, and those pages could never be unpublished again.
pub fn load_manifest(output_dir: &Path, site_id: &str) -> Result<PublishManifest, VaultError> {
    let path = manifest_path(output_dir);
    let bad = |why: String| VaultError::Io(format!("{MANIFEST_FILE} is unusable: {why}"));
    let meta = match std::fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(PublishManifest::new(site_id));
        }
        Err(e) => return Err(bad(e.to_string())),
    };
    if meta.len() > MAX_MANIFEST_BYTES {
        return Err(bad(format!("{} bytes", meta.len())));
    }
    let raw = std::fs::read_to_string(&path).map_err(|e| bad(e.to_string()))?;
    serde_json::from_str(&raw).map_err(|e| bad(e.to_string()))
}

/// Atomically persist `<output_dir>/.jasper-publish-manifest.json`.
pub fn save_manifest(output_dir: &Path, manifest: &PublishManifest) -> Result<(), VaultError> {
    let json = serde_json::to_string_pretty(manifest).map_err(|e| VaultError::Io(e.to_string()))?;
    atomic_write_json(&manifest_path(output_dir), &json).map_err(|e| VaultError::Io(e.to_string()))
}

/// Resolve a snapshot path strictly inside `<output_dir>/.jasper-publish-sources`.
pub fn resolve_snapshot_path(output_dir: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    let root = sources_root(output_dir);
    if !root.exists() {
        std::fs::create_dir_all(&root)?;
    }
    let root_canon = root.canonicalize()?;
    resolve_in_vault(&root_canon, rel)
}

/// Write a source snapshot copy into `<output_dir>/.jasper-publish-sources/<rel>`.
pub fn write_snapshot(output_dir: &Path, rel: &str, bytes: &[u8]) -> Result<(), VaultError> {
    let root = sources_root(output_dir);
    if !root.exists() {
        std::fs::create_dir_all(&root)?;
    }
    let root_canon = root.canonicalize()?;
    ensure_parent_dirs(&root_canon, rel)?;
    let target = resolve_in_vault(&root_canon, rel)?;
    atomic_write_bytes(&target, bytes)
}

/// Read the last-published source snapshot bytes for `rel` (capped at `max_bytes`).
pub fn read_snapshot(output_dir: &Path, rel: &str, max_bytes: u64) -> Result<Vec<u8>, VaultError> {
    let target = resolve_snapshot_path(output_dir, rel)?;
    let meta = std::fs::metadata(&target).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            VaultError::NotFound
        } else {
            VaultError::Io(e.to_string())
        }
    })?;
    if meta.len() > max_bytes {
        return Err(VaultError::InvalidPath(format!(
            "published snapshot too large ({} bytes, max {max_bytes})",
            meta.len()
        )));
    }
    Ok(std::fs::read(&target)?)
}

/// Remove a source snapshot file (best-effort if already absent).
pub fn remove_snapshot(output_dir: &Path, rel: &str) -> Result<(), VaultError> {
    let target = resolve_snapshot_path(output_dir, rel)?;
    if target.exists() {
        std::fs::remove_file(&target)?;
    }
    Ok(())
}
