pub mod config;
pub mod fs;
pub mod helpers;
pub mod registry;
pub mod search_meta;

// Re-export helper functions used inside the crate (e.g. in tests.rs)
#[cfg(test)]
pub(crate) use helpers::now_ms;

// Glob export each command module to automatically expose all commands,
// their Tauri macro-generated wrapper functions, and associated structs.
pub use config::*;
pub use fs::*;
pub use registry::*;
pub use search_meta::*;
