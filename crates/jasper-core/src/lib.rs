//! Shared pure-Rust vault core for Jasper (`src-tauri` and `crates/jasper-gpu`).
//!
//! Contains no Tauri, WebView, or OS GUI dependencies.

#![forbid(unsafe_code)]

pub mod file_index;
pub mod link_path;
pub mod link_resolver;
pub mod live_preview;
pub mod natural_order;
pub mod nav_policy;
pub mod scanner;
pub mod security;
pub mod unicode_fold;
pub mod vault_io;
pub mod workspace;
