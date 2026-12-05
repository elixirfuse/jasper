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

pub use jasper_core::security::{VaultError, MAX_BINARY_FILE_SIZE, MAX_TEXT_FILE_SIZE};
pub use jasper_core::vault_io::{FileStat, RenameResult};
pub use read::*;
pub use write::*;
