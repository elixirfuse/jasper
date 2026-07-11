/// Tauri command handlers for `.base` database view queries.
pub mod bases;
/// Tauri command handlers for per-vault and global settings configuration.
pub mod config;
/// Tauri command handlers for native OS font enumeration.
pub mod fonts;
/// Tauri command handlers for filesystem operations (create, read, write, rename, delete).
pub mod fs;
/// Helper utilities used across Tauri command handlers.
pub mod helpers;
/// Tauri command handlers for the plugin system (discovery/listing).
pub mod plugins;
/// Tauri command handlers for managing the vault registry.
pub mod registry;
/// Tauri command handlers for searching and extracting metadata (backlinks, tags).
pub mod search_meta;
/// Tauri command handlers for the template system (substitution, listing).
pub mod templates;
/// Tauri command handlers for the community theme system (listing, css read).
pub mod themes;
/// Tauri command handlers for the self-updater check/install flow (EH-0010).
pub mod updater;
/// Tauri command handlers for spawning detached floating windows (EH-0002).
pub mod window;

// Re-export helper functions used inside the crate (e.g. in tests.rs)
#[cfg(test)]
pub(crate) use helpers::now_ms;

// Glob export each command module to automatically expose all commands,
// their Tauri macro-generated wrapper functions, and associated structs.
pub use bases::*;
pub use config::*;
pub use fonts::*;
pub use fs::*;
pub use plugins::*;
pub use registry::*;
pub use search_meta::*;
pub use templates::*;
pub use themes::*;
pub use updater::*;
pub use window::*;
