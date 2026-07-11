//! Vault filesystem operations.
//!
//! Pure `_at(root, ..)` helpers that funnel every path through
//! [`resolve_in_vault`](crate::security::resolve_in_vault) so a
//! frontend-supplied path can never escape the vault. Each public op has a
//! matching thin `#[tauri::command]` wrapper in [`lib`](crate).

/// Platform-gated filesystem birthtime (creation time) write. Private: only
/// `write` (the save path) needs it; see `btime::set_birthtime`.
mod btime;
/// Vault filesystem read operations.
pub mod read;
/// Vault filesystem write operations.
pub mod write;

pub use read::*;
pub use write::*;

use serde::Serialize;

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
    #[error("bases: {0}")]
    Bases(String),
}

impl From<std::io::Error> for VaultError {
    fn from(e: std::io::Error) -> Self {
        VaultError::Io(e.to_string())
    }
}

impl From<crate::bases::BaseParseError> for VaultError {
    fn from(e: crate::bases::BaseParseError) -> Self {
        VaultError::Bases(e.to_string())
    }
}

/// Result of a rename/move: the old and new vault-relative paths.
#[derive(Debug, Serialize, PartialEq)]
pub struct RenameResult {
    pub old_rel: String,
    pub new_rel: String,
}

/// Files larger than this are rejected by text-read operations. An
/// accidentally-dropped large binary (media file, archive) shouldn't OOM
/// the app when opened as a note or searched.
pub const MAX_TEXT_FILE_SIZE: u64 = 10 * 1024 * 1024; // 10 MB

/// Files larger than this are rejected by binary read/write operations
/// (attachments, media). Higher than the text cap because legitimate media
/// can be large; streaming is the proper fix for anything bigger (TODO).
pub const MAX_BINARY_FILE_SIZE: u64 = 100 * 1024 * 1024; // 100 MB
