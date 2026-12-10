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
/// "Open file from outside the vault" + OS file-association routing (pure core).
pub mod external_open;
/// Import a file/folder dropped from the OS into the vault (read-only source).
pub mod folder_import;
mod fsio;
mod fsio_worker;
/// Hotkey registry loading, merging, and saving.
pub mod hotkeys;
/// Background metadata-index build with generation-tagged progress events.
pub mod indexer;
/// OS credential store secrets for Settings > Keychain.
pub mod keychain;
mod lifecycle;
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
/// Community plugin registry fetch + validation (Settings > Browse).
pub mod plugin_catalog;
/// Plugin discovery and manifest validation (EH-0003).
pub mod plugins;
mod protocol;
/// Jasper Publish: local static site generator, diff/filter engine, and preview server.
pub mod publish;
/// File Recovery: local per-device note snapshots.
pub mod recovery;
/// Search indexing and query evaluation logic.
pub mod search;
mod security;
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
    save_global, save_settings, save_window_state, should_show_starter, upsert_temporary_vault,
    upsert_vault_by_path, vaults_due_for_reopen, FrameStyle, GlobalConfig, Settings, SettingsError,
    VaultEntry, WindowState, VAULT_CONFIG_DIR,
};
pub use fsio::{
    atomic_write, atomic_write_bytes, atomic_write_bytes_with_mtime, atomic_write_with_mtime,
    create_attachment_at, create_folder_at, create_note_at, delete_at, probe_case_insensitive,
    read_file_at, read_file_binary_at, read_tree, rename_at, stat_at, write_file_at,
    write_file_binary_at, FileStat, RenameResult, VaultError,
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
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

// ── jasper-vault:// custom URI protocol (EH-0003) ───────
/// Scheme name registered with Tauri for serving vault files to the webview.
pub const VAULT_SCHEME: &str = "jasper-vault";

// ── State ───────────────────────────────────────────────
/// The coherence-critical identity of the currently-open vault. Bundled so it
/// swaps atomically — see [`AppState::identity`].
#[derive(Debug, Clone)]
pub(crate) struct VaultIdentity {
    pub(crate) root: PathBuf,
    pub(crate) token: String,
    pub(crate) id: String,
    pub(crate) case_insensitive: bool,
}

/// Application state shared across command handlers.
pub struct AppState {
    /// Identity of the open vault (root, session token, registry id,
    /// case-insensitivity) behind ONE lock, so a vault switch is a single
    /// atomic publish — the protocol handler can never observe a new session
    /// token paired with the previous vault's root (EH review #12). Published
    /// as the LAST step of opening, after the data fields below
    /// (cache/mutator/watcher/active_*) are warm; cleared on teardown.
    pub(crate) identity: Mutex<Option<VaultIdentity>>,
    pub(crate) watcher: Mutex<Option<WatcherHandle>>,
    pub(crate) recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    /// `RwLock` (not `Mutex`): read-only consumers (`query_base`,
    /// `get_backlinks`, graph/tag reads) take a shared read guard via
    /// `with_cache_read` so they no longer serialize against each other or the
    /// watcher reindex; writers (`index_path`/`remove_path`/`build`/draft
    /// overlays) take the write guard via `with_cache` (F10).
    pub(crate) cache: Arc<RwLock<MetadataCache>>,
    /// Generation/progress of the background index build that fills `cache`
    /// after a vault opens (see `indexer`). While `is_indexing()`, cache
    /// readers serve partial results instead of building synchronously.
    pub(crate) index: Arc<indexer::IndexStatus>,
    pub(crate) config: Mutex<GlobalConfig>,
    pub(crate) mutator: Mutex<Option<FsioWorker>>,
    pub(crate) active_vault_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    /// `set_vault_config` edits not yet flushed to disk, re-applied by the
    /// watcher over an external `app.json` reload (see `pending_config`).
    /// Lock AFTER `active_vault_config`, never before.
    pub(crate) pending_vault_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    pub(crate) active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    pub(crate) active_workspace: Arc<Mutex<workspace::WorkspaceState>>,
    /// Active vault's frontmatter property->widget-type registry
    /// (`.jasper/types.json`), loaded during `open_vault_root` (EH-0006).
    pub(crate) active_types_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    pub(crate) cli_daemon: Mutex<Option<cli_server::CliDaemon>>,
    /// CLI events resolved from this process's OWN argv on a cold start
    /// (before any frontend listener could exist to receive a live emit).
    /// The frontend pulls and clears this once, early in its own startup, via
    /// `cli_server::take_pending_cli_events` — a push (emit) here would race
    /// the webview's JS load and be silently lost.
    pub(crate) pending_cli_events: Mutex<Vec<(&'static str, String)>>,
    /// Externally-opened files (OS file association / Finder "Open with" /
    /// second-instance argv) waiting for their target window's frontend to
    /// come up. Separate from `pending_cli_events` because delivery is
    /// window-targeted and must work with the CLI toggle off.
    pub(crate) external_open: Mutex<external_open::ExternalOpenQueue>,
    /// Per-session Jasper Publish state (pending picker dir, cancel token, preview server).
    pub(crate) publish: publish::PublishSlots,
    /// True when launched with `--no-vault` or `JASPER_NO_VAULT=1` so startup
    /// opens the main window without auto-opening a vault or forcing the picker.
    pub(crate) no_vault_mode: std::sync::atomic::AtomicBool,
}

pub(crate) fn new_session_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf)
        .expect("OS CSPRNG (getrandom) failed — cannot secure vault protocol");
    let mut out = String::with_capacity(32);
    for b in &buf {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            identity: Mutex::new(None),
            watcher: Mutex::new(None),
            recently_written: Arc::new(Mutex::new(Vec::new())),
            cache: Arc::new(RwLock::new(MetadataCache::default())),
            index: Arc::new(indexer::IndexStatus::default()),
            config: Mutex::new(GlobalConfig::default()),
            mutator: Mutex::new(None),
            active_vault_config: Arc::new(Mutex::new(serde_json::Map::new())),
            pending_vault_config: Arc::new(Mutex::new(serde_json::Map::new())),
            active_hotkeys: Arc::new(Mutex::new(hotkeys::default_hotkeys())),
            active_workspace: Arc::new(Mutex::new(workspace::WorkspaceState::default_tree())),
            active_types_config: Arc::new(Mutex::new(serde_json::Map::new())),
            cli_daemon: Mutex::new(None),
            pending_cli_events: Mutex::new(Vec::new()),
            external_open: Mutex::new(external_open::ExternalOpenQueue::default()),
            publish: publish::PublishSlots::default(),
            no_vault_mode: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

impl AppState {
    /// Poison-tolerant lock on [`identity`](Self::identity): a panic elsewhere
    /// shouldn't turn every vault-state read into a cascade of panics (EH
    /// review #11) — recover the inner value instead.
    fn identity_guard(&self) -> std::sync::MutexGuard<'_, Option<VaultIdentity>> {
        self.identity.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Vault root, or `None` when no vault is open.
    pub(crate) fn vault_root(&self) -> Option<PathBuf> {
        self.identity_guard().as_ref().map(|i| i.root.clone())
    }

    /// Registry id of the open vault, or `None`.
    pub(crate) fn active_vault_id(&self) -> Option<String> {
        self.identity_guard().as_ref().map(|i| i.id.clone())
    }

    /// `jasper-vault://` session token of the open vault, or `None`.
    pub(crate) fn session_token(&self) -> Option<String> {
        self.identity_guard().as_ref().map(|i| i.token.clone())
    }

    /// Root + token together — the protocol handler needs both coherently, and
    /// reading them from one lock is the whole point of bundling (#12).
    pub(crate) fn root_and_token(&self) -> Option<(PathBuf, String)> {
        self.identity_guard()
            .as_ref()
            .map(|i| (i.root.clone(), i.token.clone()))
    }

    /// Whether the open vault's filesystem is case-insensitive (false if none).
    pub(crate) fn case_insensitive(&self) -> bool {
        self.identity_guard()
            .as_ref()
            .map(|i| i.case_insensitive)
            .unwrap_or(false)
    }

    /// Publish a freshly-opened vault's identity in one atomic swap.
    pub(crate) fn publish_identity(&self, identity: VaultIdentity) {
        *self.identity_guard() = Some(identity);
    }

    /// True when the open vault is a temporary "file from outside the vault"
    /// parent folder. Its automatic `.jasper/` flushes are skipped so opening a
    /// single file doesn't litter a random directory with config.
    pub(crate) fn active_vault_is_temporary(&self) -> bool {
        let Some(id) = self.active_vault_id() else {
            return false;
        };
        let cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.vaults.get(&id).is_some_and(|e| e.temporary)
    }

    /// Clear identity on teardown; a lingering `jasper-vault://` URL then 503s.
    pub(crate) fn clear_identity(&self) {
        *self.identity_guard() = None;
        self.publish.reset();
    }
}
