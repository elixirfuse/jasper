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
/// Command-line argument parsing and dispatch core.
pub mod cli;
/// CLI socket daemon, wire framing, and OS-specific integration.
pub mod cli_server;
/// Tauri command handlers exposed to the frontend.
pub mod commands;
mod config;
mod fsio;
mod fsio_worker;
/// Hotkey registry loading, merging, and saving.
pub mod hotkeys;
/// Frontmatter, tags, and link metadata extraction and caching.
pub mod metadata;
/// Navigation and link-opening policy rules.
pub mod nav_policy;
/// Markdown parsing helper utilities.
pub mod parse;
/// Plugin discovery and manifest validation (EH-0003).
pub mod plugins;
mod protocol;
/// Search indexing and query evaluation logic.
pub mod search;
mod security;
/// Encrypted sync engine E2E crypto pipeline (EH-0009, TODO.md §15).
#[cfg(feature = "sync")]
pub mod sync;
/// Community theme discovery, manifest validation, and CSS remote-ref guard.
pub mod themes;
mod types_config;
mod vault_config;
/// Vault filesystem watcher implementation using `notify-debouncer-full`.
pub mod watcher;
/// Workspace tree and state management.
pub mod workspace;

#[cfg(test)]
mod tests;

// ── Public re-exports (keep existing import paths stable) ──
pub use config::{
    delete_window_state, load_global, load_settings, load_window_state, new_vault_id,
    prune_missing, remove_vault_id, resolve_vault, save_global, save_settings, save_window_state,
    should_show_starter, upsert_vault_by_path, vaults_due_for_reopen, FrameStyle, GlobalConfig,
    Settings, SettingsError, VaultEntry, WindowState, VAULT_CONFIG_DIR,
};
pub use fsio::{
    atomic_write, atomic_write_bytes, atomic_write_bytes_with_mtime, atomic_write_with_mtime,
    create_attachment_at, create_folder_at, create_note_at, delete_at, probe_case_insensitive,
    read_file_at, read_file_binary_at, read_tree, rename_at, stat_at, write_file_at,
    write_file_binary_at, FileStat, RenameResult, VaultError,
};
pub use metadata::{MetadataCache, RewriteReport};
pub use nav_policy::{classify, NavDecision};
pub use parse::DocMeta;
pub use search::{ParsedQuery, SearchHit};
pub use security::{node_for, rel_of, resolve_in_vault, FileNode};

pub use fsio_worker::{FsioWorker, WATCHDOG as FSIO_WATCHDOG};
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
    AddVaultResult, FileMetadataView, GraphEdge, LinkRefView, RenameResultWithLinks, VaultFsInfo,
    VaultRegistryView,
};

use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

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
    pub(crate) config: Mutex<GlobalConfig>,
    pub(crate) mutator: Mutex<Option<FsioWorker>>,
    pub(crate) active_vault_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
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
            config: Mutex::new(GlobalConfig::default()),
            mutator: Mutex::new(None),
            active_vault_config: Arc::new(Mutex::new(serde_json::Map::new())),
            active_hotkeys: Arc::new(Mutex::new(hotkeys::default_hotkeys())),
            active_workspace: Arc::new(Mutex::new(workspace::WorkspaceState::default_tree())),
            active_types_config: Arc::new(Mutex::new(serde_json::Map::new())),
            cli_daemon: Mutex::new(None),
            pending_cli_events: Mutex::new(Vec::new()),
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

    /// Clear identity on teardown; a lingering `jasper-vault://` URL then 503s.
    pub(crate) fn clear_identity(&self) {
        *self.identity_guard() = None;
    }
}

/// The main entrypoint for the Jasper backend application. Initializes the Tauri builder,
/// registers custom plugins, protocols, state, commands, and starts the event loop.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        handle_second_instance(app, argv, cwd);
    }));

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        // Self-updater (EH-0010): the plugin's `check()`/`download_and_install()`
        // always minisign-verify against `plugins.updater.pubkey`
        // (tauri.conf.json) before install — see commands/updater.rs.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(AppState::default())
        .plugin(nav_policy::init())
        .register_uri_scheme_protocol(VAULT_SCHEME, protocol::handle_vault_uri)
        // Backstop cleanup for process-lifetime per-window maps: a closed window
        // must drop its stashed floating-subtree (#1) and pending-update handle
        // (#2), which are otherwise never removed and leak for the process run.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::Destroyed = event {
                let label = window.label();
                commands::window::forget_floating_subtree(label);
                commands::updater::forget_pending_update(label);
            }
        })
        .setup(|app| {
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
            }
            // EH-0006: the default "main" window ships `visible: false` (see
            // tauri.conf.json) precisely so this branch decides, once, which
            // window the user actually sees on cold start — never both.
            // EH-0005 (cold-start vault reopen) shares this branch: it will
            // extend the `else` arm to reopen `vaults_due_for_reopen` before
            // showing "main".
            let show_starter = app
                .try_state::<AppState>()
                .map(|s| should_show_starter(&s.config.lock().unwrap()))
                .unwrap_or(false);
            if show_starter {
                spawn_starter_window(app.handle());
            } else if let Some(main) = app.get_webview_window("main") {
                let _ = main.show();
            }
            let cli_enabled = app
                .try_state::<AppState>()
                .map(|s| s.config.lock().unwrap().cli)
                .unwrap_or(false);
            sync_cli_daemon(app.handle(), cli_enabled);
            if cli_enabled {
                dispatch_own_argv_on_cold_start(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::set_vault,
            commands::read_vault_tree,
            commands::read_file,
            commands::get_file_stat,
            commands::get_vault_fs_info,
            commands::write_file,
            commands::create_note,
            commands::create_attachment,
            commands::create_folder,
            commands::rename_entry,
            commands::delete_entry,
            commands::read_file_binary,
            commands::write_file_binary,
            commands::render_markdown,
            commands::get_settings,
            commands::set_settings,
            commands::get_vault_config,
            commands::set_vault_config,
            commands::save_vault_config,
            commands::get_default_hotkeys,
            commands::get_hotkeys,
            commands::set_hotkeys,
            commands::save_hotkeys,
            commands::get_workspace,
            commands::set_workspace,
            commands::save_workspace,
            commands::load_types_config,
            commands::set_types_config,
            commands::save_types_config,
            #[cfg(feature = "sync")]
            commands::save_sync_session,
            #[cfg(feature = "sync")]
            commands::get_sync_session,
            commands::search_vault,
            commands::resolve_wikilink,
            commands::get_backlinks,
            commands::overlay_draft_links,
            commands::clear_draft_overlays,
            commands::get_graph_edges,
            commands::get_file_metadata,
            commands::get_file_tags,
            commands::add_vault,
            commands::create_vault,
            commands::remove_vault,
            commands::list_vaults,
            commands::open_vault,
            commands::close_vault,
            commands::get_resource_prefix,
            commands::set_cli_enabled,
            commands::open_floating_leaf,
            commands::take_floating_subtree,
            commands::list_plugins,
            commands::get_core_plugins,
            commands::set_core_plugins,
            commands::get_community_plugins,
            commands::set_community_plugins,
            commands::read_plugin_file,
            commands::is_plugin_trusted,
            commands::trust_plugin,
            commands::list_themes,
            commands::read_theme_css,
            commands::open_themes_folder,
            commands::query_base,
            commands::list_system_fonts,
            commands::check_for_update,
            commands::install_update,
            commands::expand_template,
            commands::list_template_files,
            cli_server::register_cli,
            cli_server::take_pending_cli_events
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Spawn the singleton Starter Window (EH-0006): a small, non-resizable
/// vault picker/creator shown instead of the full "main" window when
/// [`should_show_starter`] is true. Reuses the existing frontend (loads
/// `index.html` exactly like "main") — with no vault open, `file_tree.js`'s
/// "No vault open" placeholder already drives the pick-or-create flow via
/// `selectVault()`; no separate picker page exists or is needed.
///
/// Guards against a duplicate spawn (the "starter" label already existing)
/// even though `.setup()` only runs once per process, in case a future
/// caller re-enters this path.
fn spawn_starter_window(app: &AppHandle) {
    if app.get_webview_window("starter").is_some() {
        return;
    }
    let result = WebviewWindowBuilder::new(app, "starter", WebviewUrl::App("index.html".into()))
        .title("Jasper")
        .inner_size(800.0, 650.0)
        .resizable(false)
        .center()
        .build();
    if let Err(e) = result {
        eprintln!("[startup] failed to spawn starter window: {e:?}");
    }
}

fn handle_second_instance<R: Runtime>(app: &tauri::AppHandle<R>, argv: Vec<String>, cwd: String) {
    use cli_server::AppEmitter;
    #[cfg(desktop)]
    {
        use tauri::Manager as _;
        if let Some(win) = app.get_webview_window("main") {
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cfg = state.config.lock().unwrap().clone();
    // Respect the "Command line interface" toggle here too — otherwise
    // disabling it in Settings only stops the socket daemon, not a re-launch
    // of the app itself reaching this callback with CLI-style args. The
    // window-focus behavior above still applies to any second launch
    // (double-click, `open -a Jasper`, ...), just not the argv dispatch.
    if !cfg.cli {
        return;
    }
    let active_id = state.active_vault_id();
    let request = cli::parse_cli_args(&argv, false);
    let outcome = cli::dispatch_request(&cfg, &request, &cwd, active_id.as_deref());
    match outcome {
        cli::DispatchOutcome::Events(events) => {
            let emitter = AppEmitter::new(app.clone());
            for (name, payload) in &events {
                cli::CliEmitter::emit(&emitter, name, payload);
            }
        }
        // No stdout/stderr channel back to the launching process for a
        // second-instance re-launch (unlike the socket daemon's reply line) —
        // nothing else to surface.
        cli::DispatchOutcome::Message(_) => {}
    }
}

/// Resolve this process's OWN command-line arguments as a CLI request on a
/// cold start, i.e. when no other Jasper instance was already running to
/// hand them to via [`handle_second_instance`]. The resolved events are
/// stashed in `AppState::pending_cli_events` rather than emitted immediately:
/// at this point in `.setup()` the webview hasn't necessarily loaded its JS
/// and registered a `cli://...` listener yet, so a live `emit` here would
/// race that load and be silently dropped. The frontend pulls this once,
/// early in its own startup, via `cli_server::take_pending_cli_events`.
fn dispatch_own_argv_on_cold_start(app: &AppHandle) {
    // #21: macOS Finder cold-starts pass a `-psn_0_<n>` process-serial-number
    // argument (and other launchers may inject `-`-prefixed junk);
    // `parse_cli_args` would treat it as a bare command id and queue a spurious
    // `cli://command` event. Drop `-`-prefixed tokens, keeping argv[0] (the
    // binary path).
    let argv: Vec<String> = std::env::args()
        .enumerate()
        .filter(|(i, a)| *i == 0 || !a.starts_with('-'))
        .map(|(_, a)| a)
        .collect();
    // Only a real invocation (more than just the binary path) is worth
    // resolving; a bare double-click/launcher-icon start has nothing to do.
    if argv.len() < 2 {
        return;
    }
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let cfg = state.config.lock().unwrap().clone();
    let cwd = std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let request = cli::parse_cli_args(&argv, false);
    // Nothing is open yet on a cold start, so `active_id` is always `None`.
    if let cli::DispatchOutcome::Events(events) = cli::dispatch_request(&cfg, &request, &cwd, None)
    {
        state.pending_cli_events.lock().unwrap().extend(events);
    }
}

fn startup_reconcile(app: &AppHandle) -> Result<(), SettingsError> {
    let mut cfg = load_global(app)?;
    let stale = config::prune_missing(&mut cfg);
    for id in &stale {
        let _ = delete_window_state(app, id);
    }
    if !stale.is_empty() {
        eprintln!(
            "[startup] pruned {} stale vault(s): {:?}",
            stale.len(),
            stale
        );
        save_global(app, &cfg)?;
    }
    if let Some(state) = app.try_state::<AppState>() {
        *state.config.lock().unwrap() = cfg;
    }
    Ok(())
}

pub(crate) fn sync_cli_daemon(app: &AppHandle, want_enabled: bool) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let mut guard = state.cli_daemon.lock().unwrap();
    if want_enabled && guard.is_none() {
        match cli_server::CliDaemon::spawn(app.clone()) {
            Ok(daemon) => {
                *guard = Some(daemon);
                eprintln!("[cli] daemon spawned");
            }
            Err(e) => eprintln!("[cli] daemon spawn failed: {e}"),
        }
    } else if !want_enabled && guard.take().is_some() {
        eprintln!("[cli] daemon stopped");
    }
}
