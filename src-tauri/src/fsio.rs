//! Vault filesystem operations.
//!
//! Pure `_at(root, ..)` helpers that funnel every path through
//! [`resolve_in_vault`](crate::security::resolve_in_vault) so a
//! frontend-supplied path can never escape the vault. Each public op has a
//! matching thin `#[tauri::command]` wrapper in [`lib`](crate).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use walkdir::{DirEntry, WalkDir};

use crate::security::{node_for, rel_of, resolve_in_vault, FileNode};

/// Errors from vault operations.
///
/// Serializable so the frontend receives a structured `{ code, message }`
/// instead of a panic string.
#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "code", content = "message")]
pub enum VaultError {
    #[error("no vault is open")]
    NoVault,
    #[error("path escapes the vault")]
    OutsideVault,
    #[error("invalid path: {0}")]
    InvalidPath(String),
    #[error("not found")]
    NotFound,
    #[error("already exists")]
    AlreadyExists,
    #[error("io error: {0}")]
    Io(String),
}

impl From<std::io::Error> for VaultError {
    fn from(e: std::io::Error) -> Self {
        VaultError::Io(e.to_string())
    }
}

/// Result of a rename/move: the old and new vault-relative paths.
#[derive(Debug, Serialize, PartialEq)]
pub struct RenameResult {
    pub old_rel: String,
    pub new_rel: String,
}

/// Hidden-entry test: dotfiles and `.trash` are excluded from the tree.
fn is_hidden(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.') || s == ".trash")
        .unwrap_or(false)
}

/// Walk `root` (already canonical) and return a flat, sorted node list.
///
/// Hidden entries (dotfiles, `.trash`) and their subtrees are skipped.
pub fn read_tree(root: &Path) -> Result<Vec<FileNode>, VaultError> {
    let mut nodes = Vec::new();

    let walker = WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        // depth 0 is the root itself — never filter it out, only its descendants.
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        // walkdir::Error::to_string() includes the absolute path in its message
        // ("IO error for operation on /abs/path: …"), which we must not leak.
        // Extract just the underlying io::Error description instead.
        let entry = entry.map_err(|e| {
            let msg = e
                .io_error()
                .map(|io| io.to_string())
                .unwrap_or_else(|| "directory walk error".to_owned());
            VaultError::Io(msg)
        })?;
        if entry.depth() == 0 {
            continue; // skip the root node itself
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .map_err(|_| VaultError::OutsideVault)?;
        nodes.push(FileNode {
            kind: if entry.file_type().is_dir() {
                "folder"
            } else {
                "file"
            },
            name: entry.file_name().to_string_lossy().to_string(),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

// ── FS mutations ───────────────────────────────────────
// Used for both rename and move (same fs operation). The link-rewrite
// implication (`[[wikilinks]]`) is handled by the metadata cache
// (`metadata::rewrite_links`); here we just return old+new rel so the caller
// can report it.

/// Write temp-then-rename so a crash never leaves a half-written file.
pub fn atomic_write(target: &Path, contents: &str) -> Result<(), VaultError> {
    let parent = target
        .parent()
        .ok_or_else(|| VaultError::InvalidPath("no parent".into()))?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| VaultError::Io(e.to_string()))?
        .as_nanos();
    let tmp = parent.join(format!(".jasper-tmp-{nanos}"));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, target)?;
    Ok(())
}

/// Read a vault-relative file's text contents.
pub fn read_file_at(root: &Path, rel: &str) -> Result<String, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    std::fs::read_to_string(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })
}

/// Overwrite an *existing* vault-relative file (use [`create_note_at`] for new).
pub fn write_file_at(root: &Path, rel: &str, contents: &str) -> Result<(), VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound); // write is save-over-existing; use create_note for new
    }
    atomic_write(&abs, contents)
}

/// Create a new note (errors if the path already exists). Returns its node.
pub fn create_note_at(root: &Path, rel: &str, contents: &str) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    atomic_write(&abs, contents)?;
    node_for(root, &abs)
}

/// Create a new folder (parent must already exist). Returns its node.
pub fn create_folder_at(root: &Path, rel: &str) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    std::fs::create_dir(&abs)?; // parent must already exist
    node_for(root, &abs)
}

/// Rename or move an entry within the vault.
///
/// The link-rewrite implication (`[[wikilinks]]`) is NOT handled here — it
/// belongs to the metadata cache; we just return old+new rel so it can later.
pub fn rename_at(root: &Path, from: &str, to: &str) -> Result<RenameResult, VaultError> {
    let from_abs = resolve_in_vault(root, from)?;
    if !from_abs.exists() {
        return Err(VaultError::NotFound);
    }
    let to_abs = resolve_in_vault(root, to)?;
    if to_abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    std::fs::rename(&from_abs, &to_abs)?;
    Ok(RenameResult {
        old_rel: rel_of(root, &from_abs)?,
        new_rel: rel_of(root, &to_abs)?,
    })
}

/// Delete an entry.
///
/// `mode`: `"permanent"` deletes for real; `"trash"` moves under
/// `<vault>/.trash/` (which [`read_tree`] already hides). OS system-trash is a
/// future upgrade — it needs the `trash` crate (not cached offline).
pub fn delete_at(root: &Path, rel: &str, mode: &str) -> Result<(), VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound);
    }
    match mode {
        "permanent" => {
            if abs.is_dir() {
                std::fs::remove_dir_all(&abs)?;
            } else {
                std::fs::remove_file(&abs)?;
            }
        }
        "trash" => {
            let trash = root.join(".trash");
            std::fs::create_dir_all(&trash)?;
            let name = abs
                .file_name()
                .ok_or_else(|| VaultError::InvalidPath("no file name".into()))?;
            let mut dest = trash.join(name);
            if dest.exists() {
                let nanos = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_err(|e| VaultError::Io(e.to_string()))?
                    .as_nanos();
                dest = trash.join(format!("{nanos}-{}", name.to_string_lossy()));
            }
            std::fs::rename(&abs, &dest)?;
        }
        _ => {
            return Err(VaultError::InvalidPath(format!(
                "unknown delete mode: {mode}"
            )))
        }
    }
    Ok(())
}
