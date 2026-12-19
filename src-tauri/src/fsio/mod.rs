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

/// Platform `O_NOFOLLOW | O_NONBLOCK` flags for opening untrusted files safely
/// on Unix without adding a `libc` dependency to `src-tauri`.
#[cfg(unix)]
pub(crate) fn unix_open_nofollow_nonblock_flags() -> i32 {
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100 | 0x0004
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "aarch64", target_arch = "arm")
    ))]
    {
        0x8000 | 0x0800
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(target_arch = "aarch64", target_arch = "arm"))
    ))]
    {
        0x20000 | 0x0800
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        0
    }
}
