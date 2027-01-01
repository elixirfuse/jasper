//! Jasper backend — vault filesystem core + security containment.
//!
//! THREAT MODEL (security gate):
//!  1. Note content / the frontend can ask to read or write a path, but every
//!     path is *validated*, never interpolated: [`security::resolve_in_vault`]
//!     rejects absolute paths and `..` traversal, then canonicalizes and
//!     asserts the result is still inside the (canonicalized) vault root. A
//!     path cannot escape the vault.
//!  2. Symlinks inside the vault that point outside are caught by the
//!     post-canonicalize prefix check (canonicalize resolves the link first).
//!  3. The vault root is chosen only via an explicit user action (`set_vault`);
//!     widening scope requires the user, not the page.
//!  4. A restrictive CSP (see tauri.conf.json `security.csp`) stops injected
//!     markdown/HTML from loading remote scripts.
//!
//! Design choice "Option C": all filesystem access goes through custom Rust
//! commands that enforce containment manually, instead of exposing the broad
//! tauri-plugin-fs API to JS. Smaller attack surface, at the cost of writing
//! each op ourselves.

/// Bases (`.base`) database view schema parsing (TODO.md §14).
pub mod bases;
/// Per-vault bookmarks persistence (`.jasper/bookmarks.json`).
pub mod bookmarks;
/// Command-line argument parsing and dispatch core.
pub mod cli;
/// CLI socket daemon, wire framing, and OS-specific integration.
pub mod cli_server;
/// Tauri command handlers exposed to the frontend.
pub mod commands;
mod config;
/// `jasper://` deep-link parsing and validation (pure core).
pub mod deep_link;
/// Making Jasper the system's default app for its own file types.
pub mod default_app;
/// Per-session export slots and destination/import boundary validators.
pub mod export_bridge;
/// "Open file from outside the vault" + OS file-association routing (pure core).
pub mod external_open;
/// Import a file/folder dropped from the OS into the vault (read-only source).
pub mod folder_import;
mod fsio;
mod fsio_worker;
/// ```openui note blocks: genui-lang render and prompt (off-by-default core plugin).
pub mod genui;
/// Hotkey registry loading, merging, and saving.
pub mod hotkeys;
/// Shared ureq agent defaults (TLS provider, no environment proxy).
pub(crate) mod http_agent;
#[cfg(test)]
mod http_test_server;
/// Bridge between the `jasper-import` engine and a vault session.
pub mod import_bridge;
/// Background metadata-index build with generation-tagged progress events.
pub mod indexer;
/// OS credential store secrets for Settings > Keychain.
pub mod keychain;
mod lifecycle;
/// Serializes vault open/close/switch now that they run off the main thread.
mod lifecycle_gate;
/// Frontmatter, tags, and link metadata extraction and caching.
pub mod metadata;
/// Navigation and link-opening policy rules.
pub mod nav_policy;
/// Note Composer extract: extract selection or heading into another note.
pub mod note_extract;
/// Note Composer merge: combine notes, union frontmatter, retarget links.
pub mod note_merge;
/// Read-only import of an Obsidian vault's `.obsidian/` config.
pub mod obsidian_import;
/// Markdown parsing helper utilities.
pub mod parse;
mod pending_config;
/// Periodic notes (daily, weekly, monthly, quarterly) date math, formatting, and lookup.
pub mod periodic_notes;
/// Community plugin registry fetch + validation (Settings > Browse).
pub mod plugin_catalog;
pub mod plugin_exec;
pub mod plugin_exec_proc;
pub mod plugin_fs_handles;
pub mod plugin_net;
pub mod plugin_tokens;
/// Plugin discovery and manifest validation (EH-0003).
pub mod plugins;
mod popouts;
mod protocol;
/// Jasper Publish: local static site generator, diff/filter engine, and preview server.
pub mod publish;
/// App-menu Quit (Cmd+Q) through each window's close path.
mod quit;
/// File Recovery: local per-device note snapshots.
pub mod recovery;
/// Search indexing and query evaluation logic.
pub mod search;
mod security;
/// Per-window vault sessions + the `Session` command extractor.
pub mod session;
pub use session::{AppState, Session, VaultSession};
/// CSS snippets (`.jasper/snippets/*.css`) scan/read/enable-state.
pub mod snippets;
/// Per-device startup snapshot (pre-paint of chrome before `open_vault`).
pub mod startup_snapshot;
/// Encrypted sync engine E2E crypto pipeline (EH-0009, TODO.md §15).
#[cfg(feature = "sync")]
pub mod sync;
/// Community theme discovery, manifest validation, and CSS remote-ref guard.
pub mod themes;
mod types_config;
pub mod unicode_fold;
mod vault_config;
/// "Copy settings from" a registered vault into a newly created one.
pub mod vault_copy;
/// Vault filesystem watcher implementation using `notify-debouncer-full`.
pub mod watcher;
/// Web Viewer: child-webview validation and Reader Mode HTML fetch/sanitize.
pub mod webviewer;
/// Workspace tree and state management.
pub mod workspace;

#[cfg(test)]
mod tests;

// ── Public re-exports (keep existing import paths stable) ──
pub use config::{
    delete_window_state, load_global, load_settings, load_window_state, new_vault_id,
    prune_missing, prune_temporary, reconcile_legacy_vault_path, remove_vault_id, resolve_vault,
    save_global, save_settings, save_window_state, upsert_temporary_vault, upsert_vault_by_path,
    vaults_due_for_reopen, FrameStyle, GlobalConfig, Settings, SettingsError, VaultEntry,
    WindowState, VAULT_CONFIG_DIR,
};
pub use fsio::{
    atomic_write, atomic_write_bytes, atomic_write_bytes_with_mtime, atomic_write_with_mtime,
    create_attachment_at, create_folder_at, create_note_at, delete_at, probe_case_insensitive,
    read_file_at, read_file_binary_at, read_tree, rename_at, restore_note_at, stat_at,
    write_file_at, write_file_binary_at, FileStat, RenameResult, VaultError,
};
pub use lifecycle::run;
pub use metadata::{MetadataCache, RewriteReport};
pub use nav_policy::{classify, NavDecision};
pub use parse::DocMeta;
pub use search::{ParsedQuery, SearchHit};
pub use security::{node_for, rel_of, resolve_in_vault, FileNode};

pub use fsio_worker::{FsioWorker, WATCHDOG as FSIO_WATCHDOG};
pub(crate) use lifecycle::sync_cli_daemon;
pub(crate) use watcher::start_vault_watcher;
pub use watcher::{
    filter_watcher_batch, is_config_file, FsChangedPayload, VaultConfigChangedPayload,
    VaultHotkeysChangedPayload, VaultWorkspaceChangedPayload, WatcherHandle, ECHO_WINDOW,
};

pub use vault_config::{
    load as load_vault_config, seed_defaults as seed_vault_defaults,
    split_save as split_save_vault_config, vault_config_path, APPEARANCE_KEYS,
};

pub use types_config::{load as load_types_config, save as save_types_config, types_config_path};

pub use hotkeys::{
    default_hotkeys, from_value as hotkeys_from_value, to_value as hotkeys_to_value, HotkeyMap,
};

pub use workspace::{
    from_value as workspace_from_value, to_value as workspace_to_value, WorkspaceState,
};

pub use commands::{
    AddVaultResult, CreateVaultMode, FileMetadataView, GraphEdge, LinkRefView,
    RenameResultWithLinks, VaultFsInfo, VaultRegistryView, VaultTargetInfo,
};

use std::path::PathBuf;

// ── jasper-vault:// custom URI protocol (EH-0003) ───────
/// Scheme name registered with Tauri for serving vault files to the webview.
pub const VAULT_SCHEME: &str = "jasper-vault";

/// Scheme approved plugin code is loaded from (`commands/plugin_script.rs`).
pub(crate) const PLUGIN_SCHEME: &str = "jasper-plugin";

// ── State ───────────────────────────────────────────────
/// The coherence-critical identity of the currently-open vault. Bundled so it
/// swaps atomically — see [`crate::VaultSession::identity`].
#[derive(Debug, Clone)]
pub(crate) struct VaultIdentity {
    pub(crate) root: PathBuf,
    pub(crate) token: String,
    pub(crate) id: String,
    pub(crate) case_insensitive: bool,
}

pub(crate) fn new_session_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).expect("OS CSPRNG (getrandom) failed — cannot secure vault protocol");
    let mut out = String::with_capacity(32);
    for b in &buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}
