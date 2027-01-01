/// Launch-on-startup toggle.
pub mod autostart;
/// Tauri command handlers for `.base` database view queries.
pub mod bases;
/// Tauri command handlers for per-vault and global settings configuration.
pub mod config;
/// "Open file from outside the vault" + OS file-association glue.
/// `jasper://` deep links (OS-delivered + in-app link clicks).
pub mod deep_link;
/// Settings > General > Default app.
pub mod default_app;
/// Vault & note export commands (`jasper-export` engine).
pub mod export;
pub mod external_open;
/// Import a file/folder dropped from the OS (Finder/Explorer) into the vault.
pub mod folder_import;
/// Tauri command handlers for native OS font enumeration.
pub mod fonts;
/// Tauri command handlers for filesystem operations (create, read, write, rename, delete).
pub mod fs;
/// ```openui note block render and agent prompt (`crate::genui`).
pub mod genui;
/// Helper utilities used across Tauri command handlers.
pub mod helpers;
/// Import notes from third-party exports (`jasper-import` engine).
pub mod importer;
/// Settings > Keychain: OS credential store secrets (write-only from JS).
pub mod keychain;
/// Note Composer: merge several notes into one.
pub mod merge;
/// Batched Obsidian-compatible metadata cache snapshot IPC.
pub mod meta_snapshot;
/// Clipboard HTML -> Markdown for the editor paste handler.
pub mod paste;
/// Tauri command handlers for Periodic Notes (daily, weekly, monthly, quarterly).
pub mod periodic;
/// Community plugin catalog: browse, install, update (GitHub-only).
pub mod plugin_catalog;
/// Capability-gated plugin subprocess runner (`child_process`, `jasper.exec`).
pub mod plugin_exec;
/// Native-picker outside-vault capability handle commands for plugins.
pub mod plugin_fs;
/// Plugin `requestUrl`, its connection questions and the Settings list.
pub mod plugin_permissions;
/// What trusting a plugin pins: its code and its declared permissions.
mod plugin_pin;
/// Trusting a community plugin: the native confirm and the pinned hash.
pub mod plugin_script;
pub mod plugin_trust;
/// Capability token commands for isolated Worker-runtime Jasper plugins.
pub mod plugin_worker;
/// Tauri command handlers for the plugin system (discovery/listing).
pub mod plugins;
/// Closing pop-outs safely and keeping the owner's layout in step.
pub mod popout;
/// Tauri command handlers for Jasper Publish.
pub mod publish;
/// Tauri command handlers for File Recovery snapshots/history.
pub mod recovery;
/// Tauri command handlers for managing the vault registry.
pub mod registry;
pub mod restricted;
/// Tauri command handlers for searching and extracting metadata (backlinks, tags).
pub mod search_meta;
/// Tauri command handlers for sidebar views (global properties, bookmarks).
pub mod sidebar;
/// Tauri command handlers for CSS snippets (list, read, toggle, open folder).
pub mod snippets;
/// Fast startup: background index status + per-device startup snapshot.
pub mod startup;
/// Tauri command handlers for cloud sync and version history.
pub mod sync;
/// Tauri command handler for vault-wide tag rename / move / nest.
pub mod tags;
/// Tauri command handlers for the template system (substitution, listing).
pub mod templates;
/// Tauri command handlers for the community theme system (listing, css read).
pub mod themes;
/// Tauri command handlers for the self-updater check/install flow (EH-0010).
pub mod updater;
/// Tauri command handlers for Web Viewer native child webviews.
pub mod webviewer;
/// Tauri command handlers for spawning detached floating windows (EH-0002).
pub mod window;

// Re-export helper functions used inside the crate (e.g. in tests.rs)
#[cfg(test)]
pub(crate) use helpers::now_ms;

// Glob export each command module to automatically expose all commands,
// their Tauri macro-generated wrapper functions, and associated structs.
pub use autostart::*;
pub use bases::*;
pub use config::*;
pub use deep_link::*;
pub use default_app::*;
pub use export::*;
pub use external_open::*;
pub use folder_import::*;
pub use fonts::*;
pub use fs::*;
pub use genui::*;
pub use importer::*;
pub use keychain::*;
pub use merge::*;
pub use meta_snapshot::*;
pub use paste::*;
pub use periodic::*;
pub use plugin_catalog::*;
pub use plugin_exec::*;
pub use plugin_fs::*;
pub use plugin_permissions::*;
pub use plugin_script::*;
pub use plugin_trust::*;
pub use plugin_worker::*;
pub use plugins::*;
pub use popout::*;
pub use publish::*;
pub use recovery::*;
pub use registry::*;
pub use restricted::*;
pub use search_meta::*;
pub use sidebar::*;
pub use snippets::*;
pub use startup::*;
pub use sync::*;
pub use tags::*;
pub use templates::*;
pub use themes::*;
pub use updater::*;
pub use webviewer::*;
pub use window::*;
