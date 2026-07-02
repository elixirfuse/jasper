//! Security helpers: vault path containment.
//!
//! Every filesystem op funnels through [`resolve_in_vault`], so a
//! frontend-supplied relative path can never escape the vault. See the threat
//! model in [`lib`](crate) for the full rationale.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use crate::fsio::VaultError;

/// Flat tree node matching the frontend `VAULT` shape in `src/js/data.js`
/// (`{ type/kind, name, depth }`), plus `rel_path` so later cards (rename,
/// move, watch, open) can address a node. Hierarchy lives in `rel_path` and
/// `depth`.
#[derive(Debug, Serialize, PartialEq)]
pub struct FileNode {
    pub kind: &'static str, // "file" | "folder"
    pub name: String,
    pub rel_path: String, // forward-slashed, relative to the vault root
    pub depth: usize,     // 0 = top level (matches frontend)
}

/// Resolve a frontend-supplied *relative* path to an absolute path that is
/// proven to live inside `root`. `root` MUST already be canonical.
///
/// Accepts a not-yet-existing leaf (for create/write) by canonicalizing the
/// parent instead, so a future create command can reuse this without a
/// chicken-and-egg failure — the parent still has to be inside the vault.
pub fn resolve_in_vault(root: &Path, rel: &str) -> Result<PathBuf, VaultError> {
    let rel_path = Path::new(rel);

    if rel_path.is_absolute() {
        return Err(VaultError::InvalidPath("absolute path not allowed".into()));
    }
    // Reject anything that isn't a plain forward component. In particular `..`
    // (ParentDir) is refused outright rather than normalized.
    for comp in rel_path.components() {
        match comp {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err(VaultError::InvalidPath("path traversal not allowed".into())),
        }
    }

    let joined = root.join(rel_path);
    let canonical = match joined.canonicalize() {
        Ok(p) => p,
        Err(_) => {
            // Leaf may not exist yet: canonicalize the parent, re-attach the name.
            let parent = joined
                .parent()
                .ok_or_else(|| VaultError::InvalidPath("no parent".into()))?;
            let name = joined
                .file_name()
                .ok_or_else(|| VaultError::InvalidPath("no file name".into()))?;
            parent.canonicalize()?.join(name)
        }
    };

    if !canonical.starts_with(root) {
        return Err(VaultError::OutsideVault);
    }
    Ok(canonical)
}

/// Vault-relative forward-slashed path of `abs` under `root`.
pub fn rel_of(root: &Path, abs: &Path) -> Result<String, VaultError> {
    Ok(abs
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?
        .to_string_lossy()
        .replace('\\', "/"))
}

/// Build a [`FileNode`] for an absolute path inside `root`.
pub fn node_for(root: &Path, abs: &Path) -> Result<FileNode, VaultError> {
    let rel = rel_of(root, abs)?;
    let depth = abs
        .strip_prefix(root)
        .map_err(|_| VaultError::OutsideVault)?
        .components()
        .count()
        .saturating_sub(1);
    let is_dir = std::fs::symlink_metadata(abs)?.is_dir();
    Ok(FileNode {
        kind: if is_dir { "folder" } else { "file" },
        name: abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        rel_path: rel,
        depth,
    })
}
