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

/// File stat: filesystem timestamps + size, mirroring Obsidian's
/// `gu(stat) = { ctime: birthtimeMs, mtime: mtimeMs, size }`.
///
/// `ctime_ms` is the **creation/birth** time (not inode-change time) — falls
/// back to `mtime_ms` on filesystems without birthtime support (ext4 without
/// birthtime, some network mounts). `mtime_ms` is the modification time. Both
/// are epoch milliseconds; `size` is bytes.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileStat {
    pub size: u64,
    pub mtime_ms: u128,
    pub ctime_ms: u128,
}

/// Stat a vault-relative path. Resolves through the same containment guard as
/// every other op, then reads `modified()`/`created()`/`len()`. `ctime_ms`
/// falls back to `mtime_ms` when the platform exposes no birthtime.
pub fn stat_at(root: &Path, rel: &str) -> Result<FileStat, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    let meta = std::fs::metadata(&abs).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => VaultError::NotFound,
        _ => VaultError::Io(e.to_string()),
    })?;
    let size = meta.len();
    let mtime_ms = system_time_to_ms(meta.modified().ok());
    // `created()` is unavailable on some platforms/filesystems — fall back to
    // mtime so callers always get a sensible creation timestamp.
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

/// Convert an optional `SystemTime` to epoch milliseconds. `None` → 0.
fn system_time_to_ms(t: Option<SystemTime>) -> u128 {
    t.and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Probe whether the filesystem at `root` is case-insensitive.
///
/// Mirrors Obsidian's `testInsensitive()`: writes a temp file with an
/// upper-case marker name, then checks whether the lower-cased path also
/// resolves to a file on disk (true on macOS APFS / Windows NTFS; false on
/// Linux ext4). The probe file always starts with `.` so the vault watcher
/// filters its echo, and is removed before returning. Best-effort: any IO
/// failure defaults to `false` (treat as case-sensitive — the safe default,
/// since a false `false` only causes redundant case-strict checks).
pub fn probe_case_insensitive(root: &Path) -> bool {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = root.join(format!(".JASPERCASETEST-{nanos}"));
    let lower = probe.to_string_lossy().to_lowercase();

    // Write the upper-case probe; bail to false on any error (cleanup best-effort).
    if std::fs::write(&probe, b"x").is_err() {
        let _ = std::fs::remove_file(&probe);
        return false;
    }
    // If the lowercased path exists, the FS is case-insensitive.
    let insensitive = Path::new(&lower).exists();
    let _ = std::fs::remove_file(&probe);
    insensitive
}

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
    atomic_write_with_mtime(target, contents, None)
}

/// Atomic write that optionally restores a specific `mtime_ms`.
///
/// Obsidian's `applyWriteOptions` preserves the file's apparent modified time
/// when frontmatter carries one (so a note edited via a tool that rewrites the
/// whole buffer doesn't get its `mtime` stomped to "now"). `Some(ms)` sets the
/// mtime back after the rename; `None` leaves it as the OS default (now). The
/// temp file always starts with `.` so the vault watcher filters its echo.
///
/// Birthtime (`ctime`) cannot be set portably from Rust (no stable std API;
/// macOS needs a native binding), so only mtime round-trips here — matching
/// what's actually achievable cross-platform.
///
/// `mtime_ms` is caller-supplied (ultimately IPC-controlled) so it is range
/// checked via `u64::try_from` before use — an out-of-range value errors
/// instead of silently wrapping to a bogus timestamp.
pub fn atomic_write_with_mtime(
    target: &Path,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    // `&str` is also `&[u8]`, but pass `contents.as_bytes()` through the closure
    // so the bytes-path helper stays the single source of truth for the
    // temp/rename/mtime sequence (no drift between the two variants).
    write_via_tmp(target, contents.as_bytes(), mtime_ms)
}

/// Atomic binary write (no mtime restore). See [`atomic_write_bytes_with_mtime`].
pub fn atomic_write_bytes(target: &Path, contents: &[u8]) -> Result<(), VaultError> {
    atomic_write_bytes_with_mtime(target, contents, None)
}

/// Atomic binary write that optionally restores a specific `mtime_ms`.
///
/// Byte-array twin of [`atomic_write_with_mtime`], for attachment media
/// (image/audio/video bytes) that aren't valid UTF-8 and so can't go through
/// the `&str` path. Same temp-then-rename + optional mtime-restore sequence;
/// the temp file starts with `.` so the watcher filters its echo.
pub fn atomic_write_bytes_with_mtime(
    target: &Path,
    contents: &[u8],
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    write_via_tmp(target, contents, mtime_ms)
}

/// Shared temp-then-rename + optional mtime-restore body for both the string
/// and bytes atomic-write variants. `contents` is written verbatim; the temp
/// path sits next to `target` so the rename stays same-filesystem (atomic).
///
/// Extracted so the mtime-restore block (Windows `OpenOptions::write` gotcha,
/// `u64::try_from` range check, `UNIX_EPOCH + Duration`) lives in exactly one
/// place — a previous version had it copy-pasted between the text and binary
/// paths, which is how the Windows `File::open` regression slipped in.
fn write_via_tmp(target: &Path, contents: &[u8], mtime_ms: Option<u128>) -> Result<(), VaultError> {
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
    if let Some(ms) = mtime_ms {
        let ms = u64::try_from(ms)
            .map_err(|_| VaultError::InvalidPath("mtime_ms out of range".into()))?;
        let time = UNIX_EPOCH + std::time::Duration::from_millis(ms);
        // Windows requires write access on the handle to set file times;
        // a read-only `File::open` fails with "Access is denied" (os error 5).
        let file = std::fs::OpenOptions::new().write(true).open(target)?;
        file.set_modified(time)?;
    }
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
///
/// `mtime_ms`: if `Some`, restore that mtime after writing (Obsidian
/// `applyWriteOptions` parity); `None` leaves mtime as now.
pub fn write_file_at(
    root: &Path,
    rel: &str,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<(), VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if !abs.exists() {
        return Err(VaultError::NotFound); // write is save-over-existing; use create_note for new
    }
    atomic_write_with_mtime(&abs, contents, mtime_ms)
}

/// Create a new note (errors if the path already exists). Returns its node.
///
/// `mtime_ms`: if `Some`, set that mtime on the new file (Obsidian
/// `applyWriteOptions` parity); `None` leaves mtime as now.
pub fn create_note_at(
    root: &Path,
    rel: &str,
    contents: &str,
    mtime_ms: Option<u128>,
) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    atomic_write_with_mtime(&abs, contents, mtime_ms)?;
    node_for(root, &abs)
}

/// Create a new binary attachment (errors if the path already exists).
///
/// Byte-array twin of [`create_note_at`], for attachment media (image/audio/
/// video) that isn't valid UTF-8 and so can't go through the `&str` note path.
/// The parent directory MUST already exist — same contract as `create_note_at`;
/// attachment-folder resolution (root / current-note / subfolder) is the
/// frontend's job, since it owns the per-vault config (EH-0011 §8). Returns
/// the new file's node so the caller can refresh the tree.
///
/// `mtime_ms`: if `Some`, set that mtime on the new file; `None` leaves now.
pub fn create_attachment_at(
    root: &Path,
    rel: &str,
    contents: &[u8],
    mtime_ms: Option<u128>,
) -> Result<FileNode, VaultError> {
    let abs = resolve_in_vault(root, rel)?;
    if abs.exists() {
        return Err(VaultError::AlreadyExists);
    }
    atomic_write_bytes_with_mtime(&abs, contents, mtime_ms)?;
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

/// Move `abs` (an entry already known to exist inside `root`) under
/// `<vault>/.trash/` (hidden by [`read_tree`]). Name collisions get a
/// `{nanos}-` prefix. Shared by `delete_at`'s `"trash"` mode and as the
/// fallback for `"system"` when the OS trash is unavailable.
fn move_to_vault_trash(root: &Path, abs: &Path) -> Result<(), VaultError> {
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
    std::fs::rename(abs, &dest)?;
    Ok(())
}

/// Delete an entry.
///
/// `mode`:
/// - `"permanent"`: deletes for real (`remove_dir_all` / `remove_file`).
/// - `"trash"`: soft-delete — moves under `<vault>/.trash/` (hidden by
///   [`read_tree`]); name collisions get a `{nanos}-` prefix.
/// - `"system"`: routes through the OS recycle bin via the `trash` crate
///   (Finder/Trash on macOS, Recycle Bin on Windows, FreeDesktop trash on
///   Linux). If the OS trash is unavailable (e.g. headless CI without a
///   desktop session), falls back to [`move_to_vault_trash`] so the delete
///   still succeeds instead of erroring out on platforms without a trash
///   service.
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
            move_to_vault_trash(root, &abs)?;
        }
        "system" => {
            if trash::delete(&abs).is_err() {
                move_to_vault_trash(root, &abs)?;
            }
        }
        _ => {
            return Err(VaultError::InvalidPath(format!(
                "unknown delete mode: {mode}"
            )))
        }
    }
    Ok(())
}
