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

pub mod cli;
pub mod cli_server;
pub mod commands;
mod config;
mod fsio;
mod fsio_worker;
pub mod hotkeys;
pub mod metadata;
pub mod nav_policy;
pub mod parse;
mod protocol;
pub mod search;
mod security;
mod vault_config;
pub mod workspace;

#[cfg(test)]
mod tests;

// ── Public re-exports (keep existing import paths stable) ──
pub use config::{
    delete_window_state, load_global, load_settings, load_window_state, new_vault_id,
    prune_missing, remove_vault_id, resolve_vault, save_global, save_settings, save_window_state,
    upsert_vault_by_path, FrameStyle, GlobalConfig, Settings, SettingsError, VaultEntry,
    WindowState, VAULT_CONFIG_DIR,
};
pub use fsio::{
    atomic_write, atomic_write_with_mtime, create_folder_at, create_note_at, delete_at,
    probe_case_insensitive, read_file_at, read_tree, rename_at, stat_at, write_file_at, FileStat,
    RenameResult, VaultError,
};
pub use metadata::{MetadataCache, RewriteReport};
pub use nav_policy::{classify, NavDecision};
pub use parse::DocMeta;
pub use search::{ParsedQuery, SearchHit};
pub use security::{node_for, rel_of, resolve_in_vault, FileNode};

pub use fsio_worker::{FsioWorker, WATCHDOG as FSIO_WATCHDOG};

pub use vault_config::{
    load as load_vault_config, seed_defaults as seed_vault_defaults,
    split_save as split_save_vault_config, vault_config_path, APPEARANCE_KEYS,
};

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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify_debouncer_full::{
    new_debouncer, notify::RecursiveMode, notify::Watcher, DebounceEventResult,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Runtime};

// ── jasper-vault:// custom URI protocol (EH-0003) ───────
/// Scheme name registered with Tauri for serving vault files to the webview.
pub const VAULT_SCHEME: &str = "jasper-vault";

// ── Watcher ─────────────────────────────────────────────
/// Payload emitted to the frontend for every debounced FS event.
#[derive(Debug, Clone, Serialize)]
pub struct FsChangedPayload {
    pub kind: &'static str, // "created" | "modified" | "removed" | "renamed" | "other"
    pub rel_path: String,   // forward-slashed, relative to vault root
}

/// Payload emitted to the frontend when a per-vault config file changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultConfigChangedPayload {
    /// The re-merged config map (appearance + app, app winning).
    pub config: serde_json::Map<String, serde_json::Value>,
}

/// Payload emitted to the frontend when `.jasper/hotkeys.json` changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultHotkeysChangedPayload {
    /// The re-merged hotkey map (defaults + overrides, overrides winning).
    pub hotkeys: serde_json::Value,
}

/// Payload emitted to the frontend when `.jasper/workspace.json` changes on disk
#[derive(Debug, Clone, Serialize)]
pub struct VaultWorkspaceChangedPayload {
    /// The freshly loaded workspace document.
    pub workspace: serde_json::Value,
}

/// Debouncer type returned by the watcher.
type WatcherHandle = notify_debouncer_full::Debouncer<
    notify_debouncer_full::notify::RecommendedWatcher,
    notify_debouncer_full::FileIdMap,
>;

/// Spawn (or re-spawn) a debounced watcher for `root`.
pub(crate) fn start_vault_watcher(
    root: PathBuf,
    app: AppHandle,
    recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    cache: Arc<Mutex<MetadataCache>>,
    active_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    active_workspace: Arc<Mutex<workspace::WorkspaceState>>,
) -> Option<WatcherHandle> {
    let root_for_cb = Arc::new(root.clone());
    let mut debouncer = match new_debouncer(
        Duration::from_millis(400),
        None,
        move |res: DebounceEventResult| {
            let events = match res {
                Ok(evs) => evs,
                Err(errs) => {
                    eprintln!("[watcher] debounce error(s): {:?}", errs);
                    return;
                }
            };
            let now = Instant::now();
            // Prune stale echo entries once per batch.
            {
                let mut rw = recently_written.lock().unwrap();
                rw.retain(|(_, t)| now.duration_since(*t) < ECHO_WINDOW);
            }
            let mut raw_batch: Vec<(&'static str, String)> = Vec::new();
            let mut config_dirty = false;
            let mut hotkeys_dirty = false;
            let mut workspace_dirty = false;
            for ev in events {
                use notify_debouncer_full::notify::EventKind;
                let kind: &'static str = match ev.kind {
                    EventKind::Create(_) => "created",
                    EventKind::Modify(_) => "modified",
                    EventKind::Remove(_) => "removed",
                    EventKind::Access(_) => continue,
                    _ => "other",
                };
                for path in &ev.paths {
                    let rel_path = match path.strip_prefix(&*root_for_cb) {
                        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
                        Err(_) => continue,
                    };
                    if rel_path == ".jasper/hotkeys.json" {
                        hotkeys_dirty = true;
                    } else if rel_path == ".jasper/workspace.json" {
                        workspace_dirty = true;
                    } else if is_config_file(&rel_path) {
                        config_dirty = true;
                    } else {
                        raw_batch.push((kind, rel_path));
                    }
                }
            }
            if config_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap();
                    rw.iter()
                        .any(|(p, t)| is_config_file(p) && now.duration_since(*t) < ECHO_WINDOW)
                };
                if !is_echo {
                    match vault_config::load(&root_for_cb) {
                        Ok(merged) => {
                            {
                                let mut ac = active_config.lock().unwrap();
                                *ac = merged.clone();
                            }
                            let payload = VaultConfigChangedPayload { config: merged };
                            if let Err(e) = app.emit("vault://config-changed", &payload) {
                                eprintln!("[watcher] config-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] config reload failed: {e:?}");
                        }
                    }
                }
            }
            if hotkeys_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap();
                    rw.iter().any(|(p, t)| {
                        p == ".jasper/hotkeys.json" && now.duration_since(*t) < ECHO_WINDOW
                    })
                };
                if !is_echo {
                    match hotkeys::load(&root_for_cb) {
                        Ok(merged) => {
                            let value = hotkeys::to_value(&merged);
                            {
                                let mut hk = active_hotkeys.lock().unwrap();
                                *hk = merged;
                            }
                            let payload = VaultHotkeysChangedPayload { hotkeys: value };
                            if let Err(e) = app.emit("vault://hotkeys-changed", &payload) {
                                eprintln!("[watcher] hotkeys-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] hotkeys reload failed: {e:?}");
                        }
                    }
                }
            }
            if workspace_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap();
                    rw.iter().any(|(p, t)| {
                        p == ".jasper/workspace.json" && now.duration_since(*t) < ECHO_WINDOW
                    })
                };
                if !is_echo {
                    match workspace::load(&root_for_cb) {
                        Ok(loaded) => {
                            let value = workspace::to_value(&loaded);
                            {
                                let mut ws = active_workspace.lock().unwrap();
                                *ws = loaded;
                            }
                            let payload = VaultWorkspaceChangedPayload { workspace: value };
                            if let Err(e) = app.emit("vault://workspace-changed", &payload) {
                                eprintln!("[watcher] workspace-changed emit error: {:?}", e);
                            }
                        }
                        Err(e) => {
                            eprintln!("[watcher] workspace reload failed: {e:?}");
                        }
                    }
                }
            }
            let rw = recently_written.lock().unwrap();
            let to_emit = filter_watcher_batch(&raw_batch, &rw, now);
            drop(rw);
            for (kind, rel_path) in &to_emit {
                if rel_path.ends_with(".md") {
                    let mut c = cache.lock().unwrap();
                    match *kind {
                        "removed" => c.remove_path(rel_path),
                        "created" | "modified" => {
                            if let Err(e) = c.index_path(&root_for_cb, rel_path) {
                                eprintln!("[watcher] cache reindex of {rel_path} failed: {e:?}");
                            }
                        }
                        _ => {}
                    }
                }
                let payload = FsChangedPayload {
                    kind,
                    rel_path: rel_path.clone(),
                };
                if let Err(e) = app.emit("vault://changed", &payload) {
                    eprintln!("[watcher] emit error: {:?}", e);
                }
            }
        },
    ) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[watcher] failed to create debouncer: {:?}", e);
            return None;
        }
    };

    if let Err(e) = debouncer.watcher().watch(&root, RecursiveMode::Recursive) {
        eprintln!("[watcher] failed to watch {:?}: {:?}", root, e);
        return None;
    }
    Some(debouncer)
}

// ── Watcher filtering helpers ────────────────────────────
#[doc(hidden)]
pub fn is_config_file(rel: &str) -> bool {
    matches!(rel, ".jasper/app.json" | ".jasper/appearance.json")
}

#[doc(hidden)]
pub fn filter_watcher_batch<'a>(
    batch: &[(&'a str, String)],
    recently_written: &[(String, Instant)],
    now: Instant,
) -> Vec<(&'a str, String)> {
    batch
        .iter()
        .filter(|(_, rel_path)| {
            let hidden = rel_path.split('/').any(|seg| seg.starts_with('.'));
            if hidden {
                return false;
            }
            let is_echo = recently_written
                .iter()
                .any(|(p, t)| p == rel_path && now.duration_since(*t) < ECHO_WINDOW);
            !is_echo
        })
        .cloned()
        .collect()
}

// ── State ───────────────────────────────────────────────
/// Application state shared across command handlers.
pub struct AppState {
    pub(crate) vault_root: Mutex<Option<PathBuf>>,
    pub(crate) watcher: Mutex<Option<WatcherHandle>>,
    pub(crate) recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    pub(crate) cache: Arc<Mutex<MetadataCache>>,
    pub(crate) config: Mutex<GlobalConfig>,
    pub(crate) active_vault_id: Mutex<Option<String>>,
    pub(crate) case_insensitive: Mutex<bool>,
    pub(crate) mutator: Mutex<Option<FsioWorker>>,
    pub(crate) active_vault_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    pub(crate) active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    pub(crate) active_workspace: Arc<Mutex<workspace::WorkspaceState>>,
    pub(crate) session_token: Mutex<String>,
    pub(crate) cli_daemon: Mutex<Option<cli_server::CliDaemon>>,
    /// CLI events resolved from this process's OWN argv on a cold start
    /// (before any frontend listener could exist to receive a live emit).
    /// The frontend pulls and clears this once, early in its own startup, via
    /// `cli_server::take_pending_cli_events` — a push (emit) here would race
    /// the webview's JS load and be silently lost.
    pub(crate) pending_cli_events: Mutex<Vec<(&'static str, String)>>,
}

pub(crate) const ECHO_WINDOW: Duration = Duration::from_secs(2);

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
            vault_root: Mutex::new(None),
            watcher: Mutex::new(None),
            recently_written: Arc::new(Mutex::new(Vec::new())),
            cache: Arc::new(Mutex::new(MetadataCache::default())),
            config: Mutex::new(GlobalConfig::default()),
            active_vault_id: Mutex::new(None),
            case_insensitive: Mutex::new(false),
            mutator: Mutex::new(None),
            active_vault_config: Arc::new(Mutex::new(serde_json::Map::new())),
            active_hotkeys: Arc::new(Mutex::new(hotkeys::default_hotkeys())),
            active_workspace: Arc::new(Mutex::new(workspace::WorkspaceState::default_tree())),
            session_token: Mutex::new(new_session_token()),
            cli_daemon: Mutex::new(None),
            pending_cli_events: Mutex::new(Vec::new()),
        }
    }
}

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
        .manage(AppState::default())
        .plugin(nav_policy::init())
        .register_uri_scheme_protocol(VAULT_SCHEME, protocol::handle_vault_uri)
        .setup(|app| {
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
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
            commands::create_folder,
            commands::rename_entry,
            commands::delete_entry,
            commands::render_markdown,
            commands::get_settings,
            commands::set_settings,
            commands::get_vault_config,
            commands::set_vault_config,
            commands::save_vault_config,
            commands::get_hotkeys,
            commands::set_hotkeys,
            commands::save_hotkeys,
            commands::get_workspace,
            commands::set_workspace,
            commands::save_workspace,
            commands::search_vault,
            commands::get_backlinks,
            commands::get_graph_edges,
            commands::get_file_metadata,
            commands::add_vault,
            commands::remove_vault,
            commands::list_vaults,
            commands::open_vault,
            commands::close_vault,
            commands::get_resource_prefix,
            commands::set_cli_enabled,
            cli_server::register_cli,
            cli_server::take_pending_cli_events
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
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
    let active_id = state.active_vault_id.lock().unwrap().clone();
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
    let argv: Vec<String> = std::env::args().collect();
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
