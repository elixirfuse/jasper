//! Pure-Rust UI logic shared by Jasper's frontends.
//!
//! The webview DOM layer stays in JS; this crate holds the logic that layer
//! used to run itself (untrusted-input sanitizers, matching, metadata
//! extraction) so it is memory-safe, tested once, and reusable by
//! `src-tauri` (exposed as Tauri commands) and `crates/jasper-gpu`.
//!
//! Contains no Tauri, WebView, or OS GUI dependencies.

#![forbid(unsafe_code)]

pub mod css;
pub mod fuzzy;
