//! Shared vault filesystem read operations.
//!
//! All paths funnel through [`resolve_in_vault`] to guarantee containment.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use walkdir::{DirEntry, WalkDir};

use crate::security::{
    resolve_in_vault, FileNode, VaultError, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE,
};
use crate::unicode_fold::to_nfc;

/// File stat: filesystem timestamps + size.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_ms: u128,
    pub ctime_ms: u128,
}

/// Result of a rename/move: the old and new vault-relative paths.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RenameResult {
    pub old_rel: String,
    pub new_rel: String,
}

/// Stat a vault-relative path. `ctime_ms` falls back to `mtime_ms` when the
/// platform exposes no birthtime.
pub fn stat_at(root: &Path, rel: &str) -> Result<FileStat, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    let size = meta.len();
    let mtime_ms = system_time_to_ms(meta.modified().ok());
    let ctime_ms = match meta.created() {
        Ok(t) => system_time_to_ms(Some(t)),
        Err(_) => mtime_ms,
    };
    Ok(FileStat {
        size,
        mtime_ms,
        ctime_ms,
    })
}

fn system_time_to_ms(t: Option<SystemTime>) -> u128 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Probe whether the filesystem at `root` is case-insensitive.
pub fn probe_case_insensitive(root: &Path) -> bool {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = root.join(format!(".JASPERCASETEST-{nanos}"));
    let lower = probe.to_string_lossy().to_lowercase();

    if std::fs::write(&probe, b"x").is_err() {
        let _ = std::fs::remove_file(&probe);
        return false;
    }
    let insensitive = Path::new(&lower).exists();
    let _ = std::fs::remove_file(&probe);
    insensitive
}

fn is_hidden(entry: &DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .map(|s| s.starts_with('.'))
        .unwrap_or(false)
}

/// Walk `root` (already canonical) and return a flat, sorted node list.
/// Hidden entries (dotfiles, `.trash`) and their subtrees are skipped.
pub fn read_tree(root: &Path) -> Result<Vec<FileNode>, VaultError> {
    let mut nodes = Vec::new();

    let walker = WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                let msg = e
                    .io_error()
                    .map(|io| io.to_string())
                    .unwrap_or_else(|| "directory walk error".to_owned());
                eprintln!("[read_tree] skipping unreadable entry: {msg}");
                continue;
            }
        };
        if entry.depth() == 0 {
            continue;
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
            name: to_nfc(&entry.file_name().to_string_lossy()),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Walk only the subtree at vault-relative `subdir`, returning nodes with the
/// same vault-relative `rel_path` shape as [`read_tree`].
pub fn read_tree_under(root: &Path, subdir: &str) -> Result<Vec<FileNode>, VaultError> {
    let base = resolve_in_vault(root, subdir)?;
    let mut nodes = Vec::new();

    let walker = WalkDir::new(&base)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !is_hidden(e));

    for entry in walker {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => continue,
        };
        if entry.depth() == 0 {
            continue;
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
            name: to_nfc(&entry.file_name().to_string_lossy()),
            rel_path: rel.to_string_lossy().replace('\\', "/"),
            depth: entry.depth() - 1,
        });
    }
    Ok(nodes)
}

/// Read a vault-relative file's text contents. Rejects files larger than
/// [`MAX_TEXT_FILE_SIZE`] to prevent OOM.
pub fn read_file_at(root: &Path, rel: &str) -> Result<String, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    if meta.len() > MAX_TEXT_FILE_SIZE {
        return Err(VaultError::Io(format!(
            "file too large for text read ({} bytes, max {})",
            meta.len(),
            MAX_TEXT_FILE_SIZE
        )));
    }
    std::fs::read_to_string(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })
}

/// Read a vault-relative file's raw bytes. Rejects files larger than
/// [`MAX_BINARY_FILE_SIZE`] to bound memory.
pub fn read_file_binary_at(root: &Path, rel: &str) -> Result<Vec<u8>, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    if meta.len() > MAX_BINARY_FILE_SIZE {
        return Err(VaultError::Io(format!(
            "file too large for binary read ({} bytes, max {MAX_BINARY_FILE_SIZE})",
            meta.len()
        )));
    }
    std::fs::read(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })
}

/// Walk `root`, collect `.md` file paths, skipping hidden segments.
pub fn collect_md_files(root: &Path) -> Vec<PathBuf> {
    collect_by_ext(root, &["md"])
}

/// Collect `.md` and `.canvas` file paths under `root`, skipping hidden segments.
pub fn collect_indexable_files(root: &Path) -> Vec<PathBuf> {
    collect_by_ext(root, &["md", "canvas"])
}

fn collect_by_ext(root: &Path, exts: &[&str]) -> Vec<PathBuf> {
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file()
                && e.path()
                    .extension()
                    .and_then(|x| x.to_str())
                    .map(|x| exts.iter().any(|w| x.eq_ignore_ascii_case(w)))
                    .unwrap_or(false)
        })
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Every non-hidden file under `root` as a vault-relative forward-slashed path.
pub fn collect_all_files(root: &Path) -> Vec<String> {
    WalkDir::new(root)
        .sort_by_file_name()
        .into_iter()
        .filter_entry(|e| {
            e.depth() == 0
                || e.file_name()
                    .to_str()
                    .map(|s| !s.starts_with('.'))
                    .unwrap_or(false)
        })
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            e.path()
                .strip_prefix(root)
                .ok()
                .map(|r| r.to_string_lossy().replace('\\', "/"))
        })
        .collect()
}
