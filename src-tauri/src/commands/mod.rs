/// Tauri command handlers for per-vault and global settings configuration.
pub mod config;
/// Tauri command handlers for filesystem operations (create, read, write, rename, delete).
pub mod fs;
/// Helper utilities used across Tauri command handlers.
pub mod helpers;
/// Tauri command handlers for managing the vault registry.
pub mod registry;
/// Tauri command handlers for searching and extracting metadata (backlinks, tags).
pub mod search_meta;
/// Tauri command handlers for spawning detached floating windows (EH-0002).
pub mod window;

// Re-export helper functions used inside the crate (e.g. in tests.rs)
#[cfg(test)]
pub(crate) use helpers::now_ms;

// Glob export each command module to automatically expose all commands,
// their Tauri macro-generated wrapper functions, and associated structs.
pub use config::*;
pub use fs::*;
pub use registry::*;
pub use search_meta::*;
pub use window::*;
