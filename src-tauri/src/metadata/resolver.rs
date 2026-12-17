//! Re-export of the shared resolver (moved to `jasper-core` so the native GPU
//! shell resolves links exactly like the Tauri backend).

pub use jasper_core::link_resolver::{resolve_target, strip_link_suffix, LinkIndex};
