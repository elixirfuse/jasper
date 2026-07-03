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
//!
//! Module layout (each focused, <400 lines):
//!  - [`parse`]    — markdown extract/render (shared by render, search, cache)
//!  - [`search`]   — structured query parse + vault scan
//!  - [`security`] — path containment + `FileNode`
//!  - [`fsio`]     — vault read/write/rename/delete + tree read
//!  - [`config`]   — global settings + per-vault `.jasper/` config
//!  - [`metadata`] — content-hash metadata cache (links/backlinks/rewrite)
//!  - this file    — Tauri shell: `AppState`, watcher, command wrappers

pub mod cli;
pub mod cli_server;
mod config;
mod fsio;
mod fsio_worker;
pub mod hotkeys;
pub mod metadata;
pub mod nav_policy;
pub mod parse;
pub mod search;
mod security;
mod vault_config;

// ── Public re-exports (keep existing import paths stable) ──
// Integration tests and internal modules reference `jasper_lib::search::…`,
// `jasper_lib::parse::…`, etc. Re-export the moved types so the surface is
// unchanged by the split.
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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify_debouncer_full::{
    new_debouncer, notify::RecursiveMode, notify::Watcher, DebounceEventResult,
};
use serde::Serialize;
use tauri::http::{header, response::Builder as ResponseBuilder, Response, StatusCode};
use tauri::{AppHandle, Emitter, Manager, Runtime, State, UriSchemeContext};

// ── jasper-vault:// custom URI protocol (EH-0003) ───────
/// Scheme name registered with Tauri for serving vault files to the webview.
/// All media/img embeds in the reading view resolve through this scheme.
pub const VAULT_SCHEME: &str = "jasper-vault";

// ── Watcher ─────────────────────────────────────────────
/// Payload emitted to the frontend for every debounced FS event.
#[derive(Debug, Clone, Serialize)]
pub struct FsChangedPayload {
    pub kind: &'static str, // "created" | "modified" | "removed" | "renamed" | "other"
    pub rel_path: String,   // forward-slashed, relative to vault root
}

/// Payload emitted to the frontend when a per-vault config file changes on disk
/// (hot-reload, EH-0015 §2). Carries the freshly re-merged config so the UI can
/// re-apply appearance and refresh the settings panel without a second fetch.
#[derive(Debug, Clone, Serialize)]
pub struct VaultConfigChangedPayload {
    /// The re-merged config map (appearance + app, app winning).
    pub config: serde_json::Map<String, serde_json::Value>,
}

/// Payload emitted to the frontend when `.jasper/hotkeys.json` changes on disk
/// (hot-reload, EH-0016). Carries the freshly re-merged hotkey map so the UI can
/// swap its live registry and refresh the Hotkeys settings panel.
#[derive(Debug, Clone, Serialize)]
pub struct VaultHotkeysChangedPayload {
    /// The re-merged hotkey map (defaults + overrides, overrides winning).
    pub hotkeys: serde_json::Value,
}

/// Debouncer type returned by the watcher.
type WatcherHandle = notify_debouncer_full::Debouncer<
    notify_debouncer_full::notify::RecommendedWatcher,
    notify_debouncer_full::FileIdMap,
>;

/// Spawn (or re-spawn) a debounced watcher for `root`.
///
/// Returns a debouncer whose `Drop` stops the watcher.
/// Errors here are non-fatal: we log and continue without a watcher.
///
/// `cache` is invalidated/reindexed for each emitted `.md` change so the
/// metadata cache (and thus backlinks) stays warm without a full rebuild.
fn start_vault_watcher(
    root: PathBuf,
    app: AppHandle,
    recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    cache: Arc<Mutex<MetadataCache>>,
    active_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
) -> Option<WatcherHandle> {
    let root_for_cb = Arc::new(root.clone());
    let mut debouncer = match new_debouncer(
        Duration::from_millis(400),
        None, // use the default tick rate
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
            // Build (kind, rel_path) pairs for all events in the batch,
            // partitioning per-vault config files out up-front: they live under
            // `.jasper/` (a hidden path) so [`filter_watcher_batch`] would drop
            // them; they get their own hot-reload path instead (EH-0015 §2).
            // `hotkeys.json` is partitioned out separately (EH-0016) so it can
            // reload the hotkey registry + emit its own event.
            let mut raw_batch: Vec<(&'static str, String)> = Vec::new();
            let mut config_dirty = false;
            let mut hotkeys_dirty = false;
            for ev in events {
                use notify_debouncer_full::notify::EventKind;
                let kind: &'static str = match ev.kind {
                    EventKind::Create(_) => "created",
                    EventKind::Modify(_) => "modified",
                    EventKind::Remove(_) => "removed",
                    EventKind::Access(_) => continue, // not interesting
                    _ => "other",
                };
                for path in &ev.paths {
                    let rel_path = match path.strip_prefix(&*root_for_cb) {
                        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
                        Err(_) => continue, // outside the vault, ignore
                    };
                    if rel_path == ".jasper/hotkeys.json" {
                        hotkeys_dirty = true;
                    } else if is_config_file(&rel_path) {
                        // Tracked separately; a removed/created/modified config
                        // file all mean "the on-disk config changed, reload".
                        config_dirty = true;
                    } else {
                        raw_batch.push((kind, rel_path));
                    }
                }
            }
            // ── Config hot-reload (EH-0015 §2) ──
            // The notify-debouncer's 400ms coalescing doubles as the reload
            // debounce (Obsidian uses 500ms), so one batch yields at most one
            // reload. Echo-suppress: a save we just made (recorded in
            // `recently_written` as `.jasper/app.json`/`appearance.json`) must
            // not trigger a reload back to the (identical) disk state.
            if config_dirty {
                let is_echo = {
                    let rw = recently_written.lock().unwrap();
                    rw.iter()
                        .any(|(p, t)| is_config_file(p) && now.duration_since(*t) < ECHO_WINDOW)
                };
                if !is_echo {
                    // Reload+merge from disk and swap into the active config.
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
            // ── Hotkeys hot-reload (EH-0016) ──
            // Same shape as the config reload above, but for `.jasper/hotkeys.json`.
            // Echo-suppress our own save (recorded as `.jasper/hotkeys.json`).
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
            // Apply the shared filtering logic (hidden-path + echo suppression).
            let rw = recently_written.lock().unwrap();
            let to_emit = filter_watcher_batch(&raw_batch, &rw, now);
            drop(rw);
            for (kind, rel_path) in &to_emit {
                // Keep the metadata cache warm: reindex modified/created .md
                // files, drop removed ones. Non-.md paths don't carry links.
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
/// True if a vault-relative path is one of the per-vault config files we
/// hot-reload on (EH-0015 §2). These live under `.jasper/` and are normally
/// dropped by [`filter_watcher_batch`]'s hidden-path rule; the watcher closure
/// partitions them out *before* that filter so they can trigger a config
/// reload instead. Exact-match only — no prefix, so `.jasper/snippets/x.css`
/// and plugin data files are unaffected.
///
/// `.jasper/hotkeys.json` is intentionally NOT listed here: it has its own
/// separate hot-reload branch (`hotkeys_dirty`, right below the config-dirty
/// handling in the watcher closure) with its own echo-suppression, loader
/// (`hotkeys::load`), and event (`vault://hotkeys-changed`) — folding it into
/// `is_config_file`/`vault_config::load` instead would require merging two
/// unrelated file formats into one loader, not a small change.
#[doc(hidden)]
pub fn is_config_file(rel: &str) -> bool {
    matches!(rel, ".jasper/app.json" | ".jasper/appearance.json")
}

/// Per-path filtering logic, extracted so it can be unit-tested independently
/// of the OS watcher / `AppHandle`.
///
/// Given a batch of `(kind, vault-relative path)` pairs and a recently-written
/// set, returns the subset that should be emitted (echo-suppressed paths are
/// dropped). Hidden paths (any segment starting with `.`) are also dropped.
///
/// This mirrors exactly what the watcher closure does; using this function
/// from both the closure and the tests ensures the test exercises the real
/// production path.
#[doc(hidden)]
pub fn filter_watcher_batch<'a>(
    batch: &[(&'a str, String)],
    recently_written: &[(String, Instant)],
    now: Instant,
) -> Vec<(&'a str, String)> {
    batch
        .iter()
        .filter(|(_, rel_path)| {
            // Drop hidden paths (.trash, .jasper-tmp-*, dotfiles).
            let hidden = rel_path.split('/').any(|seg| seg.starts_with('.'));
            if hidden {
                return false;
            }
            // Echo suppression: drop paths the app recently wrote.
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
///
/// The canonicalized vault root is `None` until the user picks a vault.
/// `watcher` holds the debouncer for the current vault; dropping it stops the
/// watch. `recently_written` is a short-lived log of paths the app itself
/// wrote so the watcher can ignore echo events from our own saves (echo
/// suppression). `cache` is the content-hash metadata cache kept warm by the
/// watcher. They are `Arc<Mutex<…>>` so the watcher closure (which runs on a
/// separate thread) can hold a clone of the Arc without lifetime issues.
pub struct AppState {
    vault_root: Mutex<Option<PathBuf>>,
    watcher: Mutex<Option<WatcherHandle>>,
    // Each entry is (vault-relative forward-slashed path, write time).
    // Entries older than ECHO_WINDOW are pruned on every watcher tick.
    recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    /// Content-hash metadata cache. Built on `set_vault` and kept warm by the
    /// watcher (invalidated/reindexed on every external file change). Shared
    /// with the watcher thread via Arc; commands borrow it for backlinks.
    cache: Arc<Mutex<MetadataCache>>,
    /// Global config / vault registry mirror. Loaded once at startup
    /// (`.setup`) and kept in sync with `jasper.json` by the registry
    /// commands. The single source of truth for the vault registry.
    config: Mutex<GlobalConfig>,
    /// The vault id of the currently-open vault in this (single) window, if
    /// any. `None` means no vault is open. Multi-window support will give each
    /// window its own id; for now there is one.
    active_vault_id: Mutex<Option<String>>,
    /// Whether the open vault's filesystem is case-insensitive (probed once on
    /// open via [`fsio::probe_case_insensitive`]). Later cards (metadata-cache
    /// uniqueness, wikilink resolution) read this so `[[Welcome]]` and
    /// `[[welcome]]` resolve the same file on macOS/Windows.
    case_insensitive: Mutex<bool>,
    /// Per-vault mutation serialization worker (EH-0009 `queue`). Writes,
    /// creates, renames, and deletes funnel through here so concurrent
    /// mutations can't race the FS, with a 60s watchdog. `None` when no vault
    /// is open or before the worker is spawned; mutations then fall back to a
    /// direct call so nothing breaks.
    mutator: Mutex<Option<FsioWorker>>,
    /// Per-vault config (EH-0015 §2): the merged `appearance.json`+`app.json`
    /// map for the currently-open vault. Empty until a vault is opened. Shared
    /// with the watcher thread (hot-reload) via Arc. The single in-memory
    /// source of truth for the active vault's appearance/app settings; disk is
    /// written by the debounced `save_vault_config` command.
    active_vault_config: Arc<Mutex<serde_json::Map<String, serde_json::Value>>>,
    /// Per-vault hotkey map (EH-0016): the merged defaults+overrides for the
    /// currently-open vault. Empty (default bindings) until a vault is opened;
    /// `open_vault_root` loads it. Shared with the watcher thread (hot-reload)
    /// via Arc. The single in-memory source of truth for the live registry; disk
    /// is written by the debounced `save_hotkeys` command.
    active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    /// Per-session unguessable token (32 hex) gating the `jasper-vault://`
    /// protocol (EH-0003). Generated once at startup via [`new_session_token`];
    /// stable for the process lifetime. A request whose first path segment
    /// doesn't match this is rejected with `403` by [`handle_vault_uri`].
    session_token: Mutex<String>,
    /// CLI socket daemon (EH-0006). Spawned in `.setup` when `GlobalConfig.cli`
    /// is true (or when the user flips the General→Advanced toggle later via
    /// [`set_cli_enabled`]). `None` when the daemon is disabled. Owned by state
    /// so its lifetime is the app's lifetime; dropping it shuts the daemon down.
    cli_daemon: Mutex<Option<cli_server::CliDaemon>>,
}

/// Events within this window after an app-write are treated as echoes and dropped.
const ECHO_WINDOW: Duration = Duration::from_secs(2);

/// Generate a per-session unguessable token for the `jasper-vault://` scheme
/// (EH-0003). 16 bytes from the OS CSPRNG → 32 lowercase hex chars. This token
/// is the *access control* for the protocol: a request whose first path segment
/// doesn't match it is rejected with `403`.
///
/// Unlike [`config::new_vault_id`] (a non-secret identifier derived from a
/// timestamp), this is an **access-control secret**, so it MUST come from the
/// OS CSPRNG. A `getrandom` failure means the OS entropy source is broken and
/// the process cannot be made secure — we panic rather than fall back.
fn new_session_token() -> String {
    let mut buf = [0u8; 16];
    getrandom::getrandom(&mut buf)
        .expect("OS CSPRNG (getrandom) failed — cannot secure vault protocol");
    // 16 bytes → 32 lowercase hex chars (same width as a vault id, but secret).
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
            session_token: Mutex::new(new_session_token()),
            cli_daemon: Mutex::new(None),
        }
    }
}

// ── Command helpers ────────────────────────────────────
/// Lock the vault root and run a closure against it; `NoVault` if none open.
fn with_root<T>(
    state: &State<AppState>,
    f: impl FnOnce(&Path) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let guard = state.vault_root.lock().unwrap();
    let root = guard.as_ref().ok_or(VaultError::NoVault)?;
    f(root)
}

/// Clone the canonical vault root out from under the state lock, so it can be
/// moved into a `'static` worker closure (used by [`run_mutation`]).
fn clone_root(state: &State<AppState>) -> Result<PathBuf, VaultError> {
    state
        .vault_root
        .lock()
        .unwrap()
        .as_ref()
        .cloned()
        .ok_or(VaultError::NoVault)
}

/// Record a vault-relative path as recently written so the watcher skips the echo.
fn record_write(state: &State<AppState>, rel: &str) {
    let mut rw = state.recently_written.lock().unwrap();
    // Remove any stale entry for the same path before re-inserting.
    rw.retain(|(p, _)| p != rel);
    rw.push((rel.to_owned(), Instant::now()));
}

/// Run a mutation through the per-vault worker (serialized + watchdog) when one
/// is present, else run it directly. This is the single funnel every mutating
/// command uses, so writes/creates/renames/deletes can't race the FS and a
/// stalled op is reported within the watchdog window instead of hanging.
///
/// Only holds `state.mutator`'s lock long enough to clone a cheap
/// [`fsio_worker::WorkerHandle`] out of it — NOT for the blocking
/// `submit_val` wait itself. Holding the outer lock across that wait would
/// mean a second concurrent mutation (or `open_vault_root`'s worker-respawn
/// step, which also needs this lock to swap in a fresh worker) has to wait
/// out the FIRST mutation's entire watchdog window just to even enqueue its
/// own job — turning a single 60s ceiling into a multiple of it for anyone
/// queued behind a slow or stalled op.
fn run_mutation<T, F>(state: &State<AppState>, f: F) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, VaultError> + Send + 'static,
{
    let handle = state.mutator.lock().unwrap().as_ref().map(|w| w.handle());
    match handle {
        // Serialize through the worker + watchdog.
        Some(h) => h.submit_val(f),
        // No worker (no vault open / legacy path): run directly on this thread.
        None => f(),
    }
}

/// Shared body for every mutating command: clone the vault root, run `f`
/// against it through [`run_mutation`], then record `rel` as recently written
/// so the watcher's echo suppression skips this app-originated change.
/// `write_file`/`create_note`/`create_folder`/`delete_entry` all reduce to a
/// one-line call into this instead of repeating the clone/run/record skeleton.
fn mutate_and_record<T, F>(state: &State<AppState>, rel: &str, f: F) -> Result<T, VaultError>
where
    T: Send + 'static,
    F: FnOnce(PathBuf) -> Result<T, VaultError> + Send + 'static,
{
    let root = clone_root(state)?;
    let result = run_mutation(state, move || f(root))?;
    record_write(state, rel);
    Ok(result)
}

/// Lock the shared metadata cache, lazily warm it from disk if it has never
/// been built (e.g. first call before `set_vault` warmed it), then run `f`
/// against the populated cache. This is the single access path every
/// cache-consuming command uses, so the cache is the **single source of truth**
/// for link resolution: `render_markdown`, `get_backlinks`, `get_graph_edges`,
/// and `get_file_metadata` all read from one place.
fn with_cache<T>(
    state: &State<AppState>,
    f: impl FnOnce(&MetadataCache) -> Result<T, VaultError>,
) -> Result<T, VaultError> {
    let root = {
        let guard = state.vault_root.lock().unwrap();
        guard
            .as_ref()
            .map(|r| r.clone())
            .ok_or(VaultError::NoVault)?
    };
    let cache = Arc::clone(&state.cache);
    let mut c = cache.lock().unwrap();
    // Lazy warm-up: rebuild from disk if the cache is empty. A failed build is
    // non-fatal — fall through with the empty cache so `f` sees no links rather
    // than erroring the whole command (matches the original `get_backlinks`
    // behaviour).
    if c.files.is_empty() {
        if let Ok(built) = MetadataCache::build(&root) {
            *c = built;
        }
    }
    f(&c)
}

// ── Commands ────────────────────────────────────────────
/// Core vault-open flow shared by [`set_vault`] (legacy) and [`open_vault`]
/// (registry-aware): canonicalize, read tree, build cache, retarget watcher,
/// store the root. Returns the flat tree. Pure, side-effect-free of the
/// registry so it can be reused and unit-exercised without an `AppHandle`
/// config dependency.
fn open_vault_root(
    path: &str,
    state: &State<AppState>,
    app: &AppHandle,
) -> Result<(PathBuf, Vec<FileNode>), VaultError> {
    let canonical = PathBuf::from(path).canonicalize()?;
    if !canonical.is_dir() {
        return Err(VaultError::InvalidPath("not a directory".into()));
    }
    let tree = read_tree(&canonical)?;

    // Build the metadata cache for the newly-opened vault. A failed build is
    // non-fatal (backlinks just report empty until the watcher warms it).
    let new_cache = MetadataCache::build(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] metadata cache build failed: {e:?}");
        MetadataCache::default()
    });
    *state.cache.lock().unwrap() = new_cache;

    // Load the per-vault config (EH-0015 §2): seed `.jasper/appearance.json`
    // with defaults on first open (lifting any legacy global accent/font for a
    // one-time-per-INSTALLATION upgrade — gated by `legacy_appearance_migrated`
    // so it doesn't keep re-lifting stale values into every future new vault),
    // then load+merge appearance+app into the active config. A load failure is
    // non-fatal: `inject_defaults` still gives the UI sane defaults rather than
    // a bare empty map (which would otherwise be indistinguishable from "no
    // vault open" to `get_vault_config`/`set_vault_config`).
    let already_migrated = state.config.lock().unwrap().legacy_appearance_migrated;
    let legacy = if already_migrated {
        None
    } else {
        legacy_appearance_map(app)
    };
    if let Err(e) = vault_config::seed_defaults(&canonical, legacy.as_ref()) {
        eprintln!("[vault] config seed failed: {e:?}");
    }
    if !already_migrated {
        let mut cfg = state.config.lock().unwrap();
        cfg.legacy_appearance_migrated = true;
        if let Err(e) = save_global(app, &cfg) {
            eprintln!("[vault] legacy-migration flag persist failed: {e:?}");
        }
    }
    let new_cfg = vault_config::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] config load failed: {e:?}");
        let mut defaults = serde_json::Map::new();
        vault_config::inject_defaults(&mut defaults);
        defaults
    });
    *state.active_vault_config.lock().unwrap() = new_cfg;

    // Load the per-vault hotkey map (EH-0016): defaults merged with any
    // `.jasper/hotkeys.json` overrides. A load failure is non-fatal — the
    // code-side defaults stay in place so keybindings keep working.
    let new_hk = hotkeys::load(&canonical).unwrap_or_else(|e| {
        eprintln!("[vault] hotkeys load failed: {e:?}");
        hotkeys::default_hotkeys()
    });
    *state.active_hotkeys.lock().unwrap() = new_hk;

    // Retarget the watcher: drop the old one (stops watching previous root)
    // and spin up a new debounced watcher on the new root, sharing the cache,
    // the active config, and the active hotkeys (for hot-reload).
    let rw_arc = Arc::clone(&state.recently_written);
    let cache_arc = Arc::clone(&state.cache);
    let cfg_arc = Arc::clone(&state.active_vault_config);
    let hk_arc = Arc::clone(&state.active_hotkeys);
    let new_watcher = start_vault_watcher(
        canonical.clone(),
        app.clone(),
        rw_arc,
        cache_arc,
        cfg_arc,
        hk_arc,
    );
    {
        let mut w = state.watcher.lock().unwrap();
        *w = new_watcher; // old watcher dropped here, watch stopped
    }

    // Probe case-insensitivity once (cheap, self-cleaning) so later cards and
    // the get_vault_fs_info command can expose it. Best-effort → false.
    let insensitive = fsio::probe_case_insensitive(&canonical);
    *state.case_insensitive.lock().unwrap() = insensitive;

    // (Re)spawn the per-vault mutation worker. Dropping the previous one joins
    // its thread, ensuring in-flight mutations from the prior vault drain and
    // the worker stops cleanly before we start a fresh one.
    {
        let mut m = state.mutator.lock().unwrap();
        *m = Some(FsioWorker::spawn());
    }

    Ok((canonical, tree))
}

/// Legacy open-by-path command. Kept for back-compat (older frontends / tests
/// call `set_vault` directly). Prefer [`open_vault`] for the registry flow.
#[tauri::command]
fn set_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    let (canonical, tree) = open_vault_root(&path, &state, &app)?;
    *state.vault_root.lock().unwrap() = Some(canonical);
    Ok(tree)
}

// ── Vault registry commands (EH-0009) ───────────────────
/// One registry entry surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultRegistryView {
    pub id: String,
    pub path: String,
    pub ts: u64,
    pub open: bool,
}

impl From<(&String, &VaultEntry)> for VaultRegistryView {
    fn from((id, e): (&String, &VaultEntry)) -> Self {
        VaultRegistryView {
            id: id.clone(),
            path: e.path.clone(),
            ts: e.ts,
            open: e.open,
        }
    }
}

/// Result of [`add_vault`]: the (possibly dedup-resolved) id and its path.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AddVaultResult {
    pub id: String,
    pub path: String,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Register a vault directory. Dedups by canonical path: if a registry entry
/// already points at the same path, its `ts` is bumped and its existing id is
/// returned (no duplicate created). Persists `jasper.json`. Does NOT open the
/// vault — call [`open_vault`] afterwards.
///
/// Rejects non-directory paths with [`SettingsError::Io`].
#[tauri::command]
fn add_vault(
    path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<AddVaultResult, SettingsError> {
    let canonical = PathBuf::from(&path)
        .canonicalize()
        .map_err(|e| SettingsError::Io(e.to_string()))?;
    if !canonical.is_dir() {
        return Err(SettingsError::Io("not a directory".into()));
    }
    let canon_str = canonical.to_string_lossy().into_owned();

    let mut cfg = state.config.lock().unwrap();
    let id = config::upsert_vault_by_path(&mut cfg, &canon_str, new_vault_id);
    save_global(&app, &cfg)?;
    Ok(AddVaultResult {
        id,
        path: canon_str,
    })
}

/// Remove a vault from the registry by id. Refuses (returns `false`) if the
/// vault is flagged open. Also deletes its window-state file. Persists
/// `jasper.json`.
#[tauri::command]
fn remove_vault(id: String, state: State<AppState>, app: AppHandle) -> Result<bool, SettingsError> {
    let removed = {
        let mut cfg = state.config.lock().unwrap();
        let r = config::remove_vault_id(&mut cfg, &id);
        if r {
            save_global(&app, &cfg)?;
        }
        r
    };
    if removed {
        // Best-effort window-state cleanup; a missing file is fine.
        let _ = delete_window_state(&app, &id);
    }
    Ok(removed)
}

/// List all registered vaults (sorted by id via BTreeMap ordering).
#[tauri::command]
fn list_vaults(state: State<AppState>) -> Vec<VaultRegistryView> {
    state
        .config
        .lock()
        .unwrap()
        .vaults
        .iter()
        .map(VaultRegistryView::from)
        .collect()
}

/// Open a vault by id (preferred) or path. Resolves the registry entry,
/// runs the core open flow (canonicalize / tree / cache / watcher), marks the
/// vault `open=true`, and persists `jasper.json`. Returns the flat tree.
///
/// Resolution order: exact id match → exact path match. Errors with
/// [`VaultError::NotFound`] if no registered vault matches.
#[tauri::command]
fn open_vault(
    id_or_path: String,
    state: State<AppState>,
    app: AppHandle,
) -> Result<Vec<FileNode>, VaultError> {
    // Resolve the registry entry (id first, then path).
    let (id, canon_str) = {
        let cfg = state.config.lock().unwrap();
        match config::resolve_vault(&cfg, &id_or_path) {
            Some((id, entry)) => (id, entry.path),
            None => return Err(VaultError::NotFound),
        }
    };

    // Core open flow (canonicalize/tree/cache/watcher), then store root.
    let (canonical, tree) = open_vault_root(&canon_str, &state, &app)?;
    *state.vault_root.lock().unwrap() = Some(canonical);
    *state.active_vault_id.lock().unwrap() = Some(id.clone());

    // Mark open and persist. A persist failure is non-fatal to the open itself
    // (the vault is usable in-memory) but is logged.
    {
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = true;
            entry.ts = now_ms();
        }
        if let Err(e) = save_global(&app, &cfg) {
            eprintln!("[open_vault] persist failed: {e:?}");
        }
    }
    Ok(tree)
}

/// Close the currently-open vault (single-window today): flush any pending
/// per-vault config to disk, mark the vault `open=false` in the registry,
/// persist the registry, and reset every vault-scoped `AppState` field back to
/// "no vault open". No-op if nothing is open.
///
/// The flush matters because the frontend debounces config saves (1s); an
/// explicit close could otherwise drop a pending accent/font change. The flush
/// is best-effort — a failure is logged, not fatal, so the registry still
/// marks the vault closed.
///
/// Resetting `vault_root`/`active_vault_config`/`mutator`/`watcher` matters
/// too: without it, every vault-scoped command (`read_file`, `write_file`,
/// `get_vault_config`, …) would keep succeeding against the "closed" vault
/// exactly as if it were still open, contradicting the registry's own
/// `open: false` record.
#[tauri::command]
fn close_vault(state: State<AppState>, app: AppHandle) -> Result<(), SettingsError> {
    let id_opt = state.active_vault_id.lock().unwrap().clone();
    if let Some(id) = id_opt {
        // Best-effort flush of the active per-vault config.
        if let Err(e) = flush_vault_config(&state) {
            eprintln!("[close_vault] config flush failed: {e:?}");
        }
        // Best-effort flush of any pending hotkey rebind (mirrors the config
        // flush above) — the frontend also debounces hotkey saves, so this
        // closes the same "pending change lost on close" gap for rebinds.
        if let Err(e) = flush_hotkeys(&state) {
            eprintln!("[close_vault] hotkeys flush failed: {e:?}");
        }
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = false;
        }
        save_global(&app, &cfg)?;
        drop(cfg);

        // Reset vault-scoped state so nothing keeps operating on the closed
        // vault. Dropping the old watcher/mutator here stops the watch thread
        // and joins the mutation worker (bounded by its watchdog).
        *state.vault_root.lock().unwrap() = None;
        *state.active_vault_id.lock().unwrap() = None;
        *state.active_vault_config.lock().unwrap() = serde_json::Map::new();
        *state.case_insensitive.lock().unwrap() = false;
        *state.watcher.lock().unwrap() = None;
        *state.mutator.lock().unwrap() = None;
    }
    Ok(())
}

/// Re-read the currently open vault's tree.
#[tauri::command]
fn read_vault_tree(state: State<AppState>) -> Result<Vec<FileNode>, VaultError> {
    let guard = state.vault_root.lock().unwrap();
    let root = guard.as_ref().ok_or(VaultError::NoVault)?;
    read_tree(root)
}

#[tauri::command]
fn read_file(rel: String, state: State<AppState>) -> Result<String, VaultError> {
    with_root(&state, |root| read_file_at(root, &rel))
}

/// File stat (size + mtime + creation/birth time) for a vault-relative path.
/// Mirrors Obsidian's `gu(stat)` so the properties panel and sort-by-modified
/// can read real timestamps. `ctime_ms` falls back to `mtime_ms` on filesystems
/// without birthtime support.
#[tauri::command]
fn get_file_stat(rel: String, state: State<AppState>) -> Result<FileStat, VaultError> {
    with_root(&state, |root| stat_at(root, &rel))
}

/// Vault-wide filesystem info surfaced to the frontend: whether the open
/// vault lives on a case-insensitive filesystem (macOS APFS / Windows NTFS).
/// Probed once on open; lets later cards treat `[[Welcome]]`/`[[welcome]]`
/// as the same target. `false` until a vault is opened.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct VaultFsInfo {
    pub case_insensitive: bool,
}

#[tauri::command]
fn get_vault_fs_info(state: State<AppState>) -> VaultFsInfo {
    VaultFsInfo {
        case_insensitive: *state.case_insensitive.lock().unwrap(),
    }
}

#[tauri::command]
fn write_file(
    rel: String,
    contents: String,
    mtime_ms: Option<u128>,
    state: State<AppState>,
) -> Result<(), VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        write_file_at(&root, &rel_for_op, &contents, mtime_ms)
    })
}

#[tauri::command]
fn create_note(
    rel: String,
    contents: String,
    mtime_ms: Option<u128>,
    state: State<AppState>,
) -> Result<FileNode, VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        create_note_at(&root, &rel_for_op, &contents, mtime_ms)
    })
}

#[tauri::command]
fn create_folder(rel: String, state: State<AppState>) -> Result<FileNode, VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        create_folder_at(&root, &rel_for_op)
    })
}

/// Rename or move an entry. When `update_links` is true (default), also
/// rewrites `[[wikilinks]]` across the vault that pointed at the old name;
/// the count is returned in [`RenameResultWithLinks::links_rewritten`].
///
/// The rename + link rewrite run as a single serialized mutation through the
/// worker (so they're atomic w.r.t. other mutations and covered by the 60s
/// watchdog). The cache reindex + echo-suppression happen after, on the command
/// thread, because they touch shared `AppState` mutexes.
#[tauri::command]
fn rename_entry(
    from: String,
    to: String,
    update_links: Option<bool>,
    state: State<AppState>,
) -> Result<RenameResultWithLinks, VaultError> {
    let do_rewrite = update_links.unwrap_or(true);
    let root = clone_root(&state)?;
    // Captured up front so the post-mutation reindex below uses the SAME root
    // the rename actually ran against, not whatever `state.vault_root` happens
    // to hold by the time the (possibly slow) rename+rewrite finishes.
    let reindex_root = root.clone();
    let from_for_worker = from.clone();
    let to_for_worker = to.clone();

    // Serialize: rename, then (optionally) rewrite wikilinks. Returns the
    // rename result, the rewrite count, and the affected refs (for the caller
    // to reindex + echo-suppress after).
    let outcome = run_mutation(&state, move || {
        let res = rename_at(&root, &from_for_worker, &to_for_worker)?;
        let (links_touched, refs) = if do_rewrite {
            let touched = metadata::rewrite_links(&root, &res.old_rel, &res.new_rel)
                .map_err(|e| match e {
                    metadata::RewriteError::Io(m) => VaultError::Io(m),
                })?
                .links_touched;
            let refs =
                metadata::files_referencing(&root, &res.old_rel, &res.new_rel).unwrap_or_default();
            (touched, refs)
        } else {
            (0, Vec::new())
        };
        Ok::<_, VaultError>(RenameOutcome {
            old_rel: res.old_rel,
            new_rel: res.new_rel,
            links_touched,
            refs,
        })
    })?;

    // Record both the old path (removed) and the new path (created) as
    // app-originated so the watcher doesn't echo them.
    record_write(&state, &from);
    record_write(&state, &to);
    // Touch every file whose links we rewrote so the watcher doesn't echo them,
    // and reindex those files in the cache so backlinks stay consistent —
    // but only if the vault we renamed within is still the active one. A
    // vault switch landing between the rename completing and this reindex
    // would otherwise pollute a DIFFERENT vault's cache with entries keyed by
    // this vault's relative paths (state.cache's Arc is never replaced, only
    // its guarded contents are, by `open_vault_root`).
    if outcome.links_touched > 0 {
        let still_same_vault =
            state.vault_root.lock().unwrap().as_deref() == Some(reindex_root.as_path());
        if still_same_vault {
            let cache = Arc::clone(&state.cache);
            for rel in &outcome.refs {
                record_write(&state, rel);
                let mut c = cache.lock().unwrap();
                let _ = c.index_path(&reindex_root, rel);
            }
        } else {
            eprintln!(
                "[rename_entry] vault changed mid-rename; skipping cache reindex for {} touched file(s)",
                outcome.refs.len()
            );
        }
    }
    Ok(RenameResultWithLinks {
        old_rel: outcome.old_rel,
        new_rel: outcome.new_rel,
        links_rewritten: outcome.links_touched,
    })
}

/// Internal result of a serialized rename + link-rewrite pass.
struct RenameOutcome {
    old_rel: String,
    new_rel: String,
    links_touched: usize,
    refs: Vec<String>,
}

/// Extended rename result carrying the count of `[[wikilinks]]` rewritten.
#[derive(Debug, Serialize, PartialEq)]
pub struct RenameResultWithLinks {
    pub old_rel: String,
    pub new_rel: String,
    pub links_rewritten: usize,
}

#[tauri::command]
fn delete_entry(rel: String, mode: String, state: State<AppState>) -> Result<(), VaultError> {
    let rel_for_op = rel.clone();
    mutate_and_record(&state, &rel, move |root| {
        delete_at(&root, &rel_for_op, &mode)
    })
}

// ── Global settings commands (EH-0009) ─────────────────
/// Return the current in-memory global config (single source of truth). The
/// startup reconcile populated it from `jasper.json`; registry commands keep
/// it in sync. Holds the vault registry and global flags only — appearance is
/// per-vault (see [`get_vault_config`]).
#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<Settings, SettingsError> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persist global flags, **merged** with the existing registry so a settings
/// object from the frontend can never clobber the vault map. Only the global
/// flag fields are taken from `settings`; the registry already in
/// `state.config` is preserved. (Appearance is per-vault — see
/// `set_vault_config`/`save_vault_config`.)
#[tauri::command]
fn set_settings(
    app: AppHandle,
    settings: Settings,
    state: State<AppState>,
) -> Result<(), SettingsError> {
    let mut cfg = state.config.lock().unwrap();
    cfg.insider = settings.insider;
    cfg.update_disabled = settings.update_disabled;
    cfg.disable_gpu = settings.disable_gpu;
    cfg.frame = settings.frame;
    cfg.cli = settings.cli;
    cfg.vault_path = settings.vault_path;
    // If the CLI flag flipped, spawn or stop the daemon to match (EH-0006).
    // A failure to spawn is non-fatal: log and leave `cli_daemon` None so the
    // toggle still reflects intent on next startup.
    sync_cli_daemon(&app, cfg.cli);
    save_global(&app, &cfg)
}

/// Toggle just the CLI flag without rewriting the whole settings object. Spawns
/// or stops the daemon to match. The General→Advanced checkbox calls this.
#[tauri::command]
fn set_cli_enabled(
    enabled: bool,
    state: State<AppState>,
    app: AppHandle,
) -> Result<(), SettingsError> {
    {
        let mut cfg = state.config.lock().unwrap();
        cfg.cli = enabled;
        save_global(&app, &cfg)?;
    }
    sync_cli_daemon(&app, enabled);
    Ok(())
}

/// Bring the running CLI daemon in line with `want_enabled`: spawn if needed,
/// drop if no longer wanted. Best-effort: a spawn failure is logged. Used by
/// [`set_settings`], [`set_cli_enabled`], and the `.setup` hook.
fn sync_cli_daemon(app: &AppHandle, want_enabled: bool) {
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
    } else if !want_enabled {
        // Drop tears the daemon down (bounded-join).
        if guard.take().is_some() {
            eprintln!("[cli] daemon stopped");
        }
    }
}

// ── jasper-vault:// resource prefix (EH-0003) ───────────
/// Return the URL prefix the frontend prepends to vault-relative media paths to
/// build `jasper-vault://` resource URLs: `{scheme}://{token}/`. The token is
/// generated once at startup and is the access-control secret for the protocol
/// handler — a request whose first path segment doesn't match it is rejected
/// with `403`.
///
/// Requires a vault to be open (`NoVault` otherwise): the prefix is only useful
/// when the handler can resolve a path inside an actual vault root.
#[tauri::command]
fn get_resource_prefix(state: State<AppState>) -> Result<String, VaultError> {
    // Guard: mirror the other vault-scoped commands so a no-vault call gets a
    // structured error rather than a useless prefix.
    {
        let guard = state.vault_root.lock().unwrap();
        if guard.is_none() {
            return Err(VaultError::NoVault);
        }
    }
    let token = state.session_token.lock().unwrap().clone();
    Ok(format!("{VAULT_SCHEME}://{token}/"))
}

// ── Per-vault config commands (EH-0015 §2) ──────────────
/// Return the active vault's merged config (appearance + app, app winning) —
/// the single in-memory source of truth. Errors `NoVault` if no vault is open.
///
/// Gates on `state.vault_root` (like [`get_resource_prefix`]), NOT on whether
/// `active_vault_config` happens to be empty: a `vault_config::load` failure
/// at open time (e.g. malformed `.jasper/app.json`) is defaulted, not left
/// empty (see `open_vault_root`), but checking `vault_root` directly is the
/// robust fix either way — it can't be confused by a genuinely open vault
/// whose config map happens to be empty for some other reason.
#[tauri::command]
fn get_vault_config(
    state: State<AppState>,
) -> Result<serde_json::Map<String, serde_json::Value>, VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(state.active_vault_config.lock().unwrap().clone())
}

/// Update one key in the active vault config **in memory only** (immediate
/// consistency for the UI); the frontend follows up with a debounced
/// [`save_vault_config`] to flush to disk. `value` may be any JSON value.
/// Errors `NoVault` if no vault is open (checked via `state.vault_root`, see
/// [`get_vault_config`]).
#[tauri::command]
fn set_vault_config(
    key: String,
    value: serde_json::Value,
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    state.active_vault_config.lock().unwrap().insert(key, value);
    Ok(())
}

/// Flush the active vault config to `.jasper/{appearance,app}.json` via the
/// serialized mutation worker (FS race protection + watchdog). Records the two
/// written paths as recently-written so the watcher's hot-reload treats them as
/// echoes (no reload of the identical state we just saved). Errors `NoVault`
/// if no vault is open.
#[tauri::command]
fn save_vault_config(state: State<AppState>) -> Result<(), VaultError> {
    flush_vault_config(&state)
}

/// Shared flush body used by [`save_vault_config`] (debounced frontend flush)
/// and [`close_vault`] (pre-close flush). Snapshots the active config, split-
/// saves it through the mutation worker, then echo-suppresses the two paths.
fn flush_vault_config(state: &State<AppState>) -> Result<(), VaultError> {
    // `clone_root` already establishes NoVault via `state.vault_root` — don't
    // ALSO gate on `active_vault_config` being non-empty (redundant, and was
    // previously wrong: it could return NoVault here even after `clone_root`
    // had just confirmed a vault genuinely is open).
    let root = clone_root(state)?;
    let snapshot = state.active_vault_config.lock().unwrap().clone();
    run_mutation(state, move || {
        vault_config::split_save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    // Echo-suppress both written files so our own save doesn't trigger reload.
    record_write(state, ".jasper/appearance.json");
    record_write(state, ".jasper/app.json");
    Ok(())
}

// ── Per-vault hotkeys commands (EH-0016) ────────────────
/// Return the active vault's merged hotkey map (defaults + overrides, overrides
/// winning) — the single in-memory source of truth for the live keybinding
/// registry. Mirrors [`get_vault_config`]: gates on `state.vault_root`, not on
/// whether the map is empty (a freshly-defaulted map is valid). Returns a JSON
/// object of shape `{ commandId: [chord, ...] }`.
#[tauri::command]
fn get_hotkeys(state: State<AppState>) -> Result<serde_json::Value, VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    Ok(hotkeys::to_value(&state.active_hotkeys.lock().unwrap()))
}

/// Replace the active in-memory hotkey map **in memory only** (immediate UI
/// consistency); the frontend follows up with a debounced [`save_hotkeys`] to
/// flush to disk. `map` is the full effective map (defaults + overrides) of
/// shape `{ commandId: [chord, ...] }`. Errors `NoVault` if no vault is open.
#[tauri::command]
fn set_hotkeys(
    map: serde_json::Map<String, serde_json::Value>,
    state: State<AppState>,
) -> Result<(), VaultError> {
    if state.vault_root.lock().unwrap().is_none() {
        return Err(VaultError::NoVault);
    }
    *state.active_hotkeys.lock().unwrap() = hotkeys::from_value(&map);
    Ok(())
}

/// Flush the active hotkey map to `.jasper/hotkeys.json` (overrides-only) via
/// the serialized mutation worker (FS race protection + watchdog), then echo-
/// suppress so the watcher's hot-reload treats it as an echo. Errors `NoVault`
/// if no vault is open.
#[tauri::command]
fn save_hotkeys(state: State<AppState>) -> Result<(), VaultError> {
    flush_hotkeys(&state)
}

/// Shared flush body used by [`save_hotkeys`] (debounced frontend flush) and
/// [`close_vault`] (pre-close flush) — mirrors [`flush_vault_config`]. Without
/// a close-time flush, a rebind made within the frontend's debounce window
/// would be silently lost if the vault closes (or the app quits) before the
/// timer fires.
fn flush_hotkeys(state: &State<AppState>) -> Result<(), VaultError> {
    let root = clone_root(state)?;
    let snapshot = state.active_hotkeys.lock().unwrap().clone();
    run_mutation(state, move || {
        hotkeys::save(&root, &snapshot).map_err(|e| VaultError::Io(e.to_string()))
    })?;
    // Echo-suppress so our own save doesn't trigger a reload.
    record_write(state, ".jasper/hotkeys.json");
    Ok(())
}

// ── Search command (EH-0010) ────────────────────────────
/// Search the open vault with a structured query string.
///
/// Returns ranked [`SearchHit`] objects.
/// Errors with `VaultError::NoVault` if no vault is open.
#[tauri::command]
fn search_vault(query: String, state: State<AppState>) -> Result<Vec<SearchHit>, VaultError> {
    let parsed = search::parse_query(&query);
    with_root(&state, |root| Ok(search::search_vault(root, &parsed)))
}

// ── Markdown rendering command ──────────────────────────
/// Read `rel` from the vault, render it to sanitized HTML, and return the
/// HTML string. Wikilinks are resolved against the metadata cache — the
/// **single source of truth** for link resolution — via
/// [`metadata::resolve_target`]: a target matches if any cached vault file's
/// name (without extension) equals the target (case-insensitive, first match
/// wins). The cache's file set is the same `.md` path list the link maps use,
/// so the rendered reading view always agrees with backlinks and the graph.
///
/// CSP note: the returned HTML is injected via innerHTML by the frontend. The
/// existing CSP in tauri.conf.json blocks remote scripts, so rendered HTML
/// from local vault files cannot exfiltrate data or load remote code.
#[tauri::command]
fn render_markdown(rel: String, state: State<AppState>) -> Result<String, VaultError> {
    // Read raw markdown text from vault.
    let markdown = with_root(&state, |root| read_file_at(root, &rel))?;

    // Resolve wikilinks from the metadata cache (the single source of truth)
    // rather than re-reading the file tree on every render. `with_cache` lazily
    // warms the cache if it was never built.
    let vault_files: Vec<String> = with_cache(&state, |c| Ok(c.files.keys().cloned().collect()))?;

    let html = parse::render(&markdown, |target| {
        metadata::resolve_target(target, &vault_files)
    });
    Ok(html)
}

// ── Backlinks command (metadata cache) ──────────────────
/// Return the backlinks for a file: every other file that links to it.
///
/// Computed from the shared metadata cache (kept warm by the watcher). If the
/// cache is empty (e.g. first call before `set_vault` warmed it), it is rebuilt
/// lazily from disk by [`with_cache`].
#[tauri::command]
fn get_backlinks(
    rel: String,
    state: State<AppState>,
) -> Result<Vec<metadata::BacklinkHit>, VaultError> {
    with_cache(&state, |c| Ok(c.backlinks(&rel)))
}

// ── Graph edges command (metadata cache, EH-0018) ───────
/// One resolved link edge in the vault graph.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct GraphEdge {
    /// Vault-relative path of the file that contains the link (source).
    pub source: String,
    /// Vault-relative path of the linked file (target).
    pub target: String,
    /// Number of times `source` links to `target`.
    pub weight: usize,
}

/// Return every resolved link edge in the vault, flattened from the metadata
/// cache's `resolved` map. This is what the graph view reads instead of
/// re-deriving a link map — the cache is the single source of truth, shared
/// with backlinks and the reading view.
#[tauri::command]
fn get_graph_edges(state: State<AppState>) -> Result<Vec<GraphEdge>, VaultError> {
    with_cache(&state, |c| {
        Ok(c.graph_edges()
            .into_iter()
            .map(|(source, target, weight)| GraphEdge {
                source,
                target,
                weight,
            })
            .collect())
    })
}

// ── File metadata command (metadata cache, properties) ──
/// One `[[wikilink]]` occurrence, surfaced to the frontend.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct LinkRefView {
    pub link: String,
    pub display: String,
    /// 1-based source line number.
    pub line_no: usize,
}

/// A file's parsed metadata, surfaced to the frontend for the properties panel.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FileMetadataView {
    pub tags: Vec<String>,
    pub links: Vec<LinkRefView>,
    pub frontmatter: Option<std::collections::HashMap<String, String>>,
    /// Total number of outgoing `[[wikilinks]]` (resolved + unresolved).
    pub link_count: usize,
}

/// Return the parsed metadata (tags, links, frontmatter) for a single file,
/// read from the metadata cache. Not-found / non-`.md` files return an empty
/// view rather than an error, so the properties panel can render an empty state.
#[tauri::command]
fn get_file_metadata(rel: String, state: State<AppState>) -> Result<FileMetadataView, VaultError> {
    with_cache(&state, |c| {
        let Some(file_meta) = c.files.get(&rel) else {
            return Ok(FileMetadataView {
                tags: Vec::new(),
                links: Vec::new(),
                frontmatter: None,
                link_count: 0,
            });
        };
        let Some(md) = c.meta.get(&file_meta.hash) else {
            return Ok(FileMetadataView {
                tags: Vec::new(),
                links: Vec::new(),
                frontmatter: None,
                link_count: 0,
            });
        };
        Ok(FileMetadataView {
            link_count: md.links.len(),
            links: md
                .links
                .iter()
                .map(|l| LinkRefView {
                    link: l.link.clone(),
                    display: l.display.clone(),
                    line_no: l.line,
                })
                .collect(),
            tags: md.tags.clone(),
            frontmatter: md.frontmatter.clone(),
        })
    })
}

// ═══════════════════════════════════════════════════════════════════════
// jasper-vault:// custom URI protocol handler (EH-0003)
// ═══════════════════════════════════════════════════════════════════════
//
// Serves vault files (images/audio/video/binary) to the webview via a
// session-token-gated custom scheme. STRICTER than Obsidian's app:// design:
// in addition to the unguessable per-session token (the only guard Obsidian
// applies to its file-serving branch), Jasper also enforces vault containment
// via [`security::resolve_in_vault`] — so even a leaked token can't read
// outside the open vault. This closes the CVE-2023-2110 path-traversal
// guardrail flagged in TODO §5.
//
// The URL shape is `jasper-vault://<token>/<vault-rel-path>?<mtime>`. The token
// is the URL host; everything after the first `/` is the vault-relative path.
//
// The handler is split into pure helpers so the resolution logic is
// unit-testable without spinning a Tauri runtime:
//   - [`vault_uri_rel_path`] — parse `request.uri()` → (token, rel_path)
//   - [`mime_for_ext`]       — extension → Content-Type
//   - [`parse_byte_range`]   — `Range: bytes=…` header → (start, end)
//   - [`build_vault_response`] — the pure core: assemble the HTTP response

/// A parsed HTTP byte-range request. `end` is inclusive (matches the
/// `bytes=start-end` wire format and `Content-Range` semantics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ByteRange {
    start: u64,
    end: u64, // inclusive
}

/// Parse a `Range: bytes=start-end` header value. Supports:
/// - `bytes=0-9`      → Some(0..=9)
/// - `bytes=10-`      → Some(10..=total-1) (suffix-from)
/// - `bytes=-500`     → Some(total-500..=total-1) (last 500 bytes)
///
/// Returns `None` for malformed values (caller emits `416`). `total` is the
/// full file size, needed to resolve open-ended / suffix ranges.
fn parse_byte_range(header: &str, total: u64) -> Option<ByteRange> {
    let h = header.strip_prefix("bytes=")?.trim();
    let (start_s, end_s) = h.split_once('-')?;

    // bytes=-N  → last N bytes
    if start_s.is_empty() {
        let n: u64 = end_s.trim().parse().ok()?;
        if n == 0 || total == 0 {
            return None;
        }
        let start = total.saturating_sub(n);
        return Some(ByteRange {
            start,
            end: total - 1,
        });
    }

    let start: u64 = start_s.trim().parse().ok()?;
    // bytes=N-  → from N to end
    if end_s.is_empty() {
        if start >= total || total == 0 {
            return None;
        }
        return Some(ByteRange {
            start,
            end: total - 1,
        });
    }

    // bytes=N-M → N..=M
    let end: u64 = end_s.trim().parse().ok()?;
    if start > end || total == 0 {
        return None;
    }
    // Clamp end to the last byte; RFC 7233 allows end >= total (serve to EOF).
    let end = end.min(total - 1);
    if start > end {
        return None;
    }
    Some(ByteRange { start, end })
}

/// Map a file extension to a MIME type for `Content-Type`. Falls back to
/// `application/octet-stream` for unknown types — the browser still renders
/// images/audio/video correctly because the tag, not the header, drives
/// handling. Stays tiny: only the embeddable vault media types from TODO §8.
fn mime_for_ext(path: &str) -> &'static str {
    // Only the last path SEGMENT's extension counts, and only if that segment
    // actually contains a dot — a dot-less filename (e.g. a vault-root file
    // literally named "pdf") must fall through to the default arm, not be
    // treated as if its whole name were the extension.
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = match name.rfind('.') {
        Some(idx) => &name[idx + 1..],
        None => "",
    };
    // Lowercase ASCII compare without allocating.
    match ext.to_ascii_lowercase().as_str() {
        // images
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        // audio
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "m4a" => "audio/mp4",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "aac" => "audio/aac",
        // video
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        // documents (§8 embeds)
        "pdf" => "application/pdf",
        // text-ish
        "md" => "text/markdown; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Split a `jasper-vault://` request URI into the token (host) and the
/// vault-relative path. Strips `?query` and `#fragment` and percent-decodes the
/// path. Returns `None` if there is no path after the token.
///
/// `uri` is the full request target, e.g. `jasper-vault://<token>/a/b.png?mt=1`.
fn vault_uri_rel_path(uri: &str) -> Option<(&str, String)> {
    // Strip scheme + `://`.
    let rest = uri.strip_prefix(&format!("{VAULT_SCHEME}://"))?;
    // Cut query and fragment.
    let rest = rest.split('?').next().unwrap_or(rest);
    let rest = rest.split('#').next().unwrap_or(rest);
    // Token is everything up to the first `/`; the path is the rest (still
    // percent-encoded at this point).
    let (token, encoded_path) = rest.split_once('/')?;
    if token.is_empty() {
        return None;
    }
    // Percent-decode the path (frontends build URLs from vault paths that may
    // contain spaces / non-ASCII). `+` is NOT treated as space here (this is the
    // path component, not the query).
    let decoded = percent_decode_path(encoded_path);
    if decoded.is_empty() {
        return None;
    }
    Some((token, decoded))
}

/// Percent-decode a path component. Replaces `%XX` sequences with the raw bytes
/// and decodes them as UTF-8 lossily (vault paths are UTF-8 on all target OSes).
/// `+` is NOT treated as space (that's a query-string convention, not this
/// path component) — `percent_decode_str` matches that, unlike `form_urlencoded`.
fn percent_decode_path(s: &str) -> String {
    percent_encoding::percent_decode_str(s)
        .decode_utf8_lossy()
        .into_owned()
}

/// Build the HTTP response for one vault-file request. This is the pure core
/// of the protocol handler — it takes the resolved inputs (token, vault root,
/// raw request URI, optional Range header) and returns a `Response<Vec<u8>>`,
/// so it is unit-testable without a Tauri runtime.
///
/// Status matrix (TODO §3):
///  - token mismatch                                 → `403 Forbidden`
///  - path that escapes the vault (`..` / absolute)  → `400 Bad Request`
///  - missing / unreadable file                      → `404 Not Found`
///  - malformed Range                                → `416 Range Not Satisfiable`
///  - valid Range                                    → `206 Partial Content`
///  - otherwise                                      → `200 OK`
///
/// Every response carries `Access-Control-Allow-Origin: *`,
/// `X-Frame-Options: DENY`, and `Accept-Ranges: bytes` (TODO §3 security
/// headers).
fn build_vault_response(
    uri: &str,
    range_header: Option<&str>,
    token: &str,
    root: &Path,
) -> Response<Vec<u8>> {
    // Standard security headers applied to every response (TODO §3).
    fn security_headers(b: ResponseBuilder) -> ResponseBuilder {
        b.header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .header(header::X_FRAME_OPTIONS, "DENY")
            .header(header::ACCEPT_RANGES, "bytes")
    }

    let empty = |status: StatusCode| {
        security_headers(ResponseBuilder::new())
            .status(status)
            .body(Vec::new())
            .unwrap()
    };

    // 1. Parse + token check.
    let (req_token, rel) = match vault_uri_rel_path(uri) {
        Some(v) => v,
        None => return empty(StatusCode::BAD_REQUEST),
    };
    if req_token != token {
        // Access-control failure: do NOT echo the token or reveal why.
        return empty(StatusCode::FORBIDDEN);
    }

    // 2. Containment: reuse the same resolver every FS command uses, so there
    //    is a single chokepoint for path validation (CVE-2023-2110 guardrail).
    let abs = match security::resolve_in_vault(root, &rel) {
        Ok(p) => p,
        Err(_) => return empty(StatusCode::BAD_REQUEST),
    };

    // 3. Read the file. Missing/unreadable → 404 (no path leak in the body).
    let data = match std::fs::read(&abs) {
        Ok(d) => d,
        Err(_) => return empty(StatusCode::NOT_FOUND),
    };
    let total = data.len() as u64;
    let mime = mime_for_ext(&rel);

    // 4. Range handling (TODO §3, EH-0003 §3). No Range → full 200.
    if let Some(range_str) = range_header {
        match parse_byte_range(range_str, total) {
            Some(r) => {
                let start = r.start as usize;
                let end = r.end as usize; // inclusive
                                          // Slice is non-empty: parse_byte_range rejects start>end.
                let slice = data[start..=end].to_vec();
                let len = slice.len();
                return security_headers(ResponseBuilder::new())
                    .status(StatusCode::PARTIAL_CONTENT)
                    .header(
                        header::CONTENT_RANGE,
                        format!("bytes {}-{}/{}", r.start, r.end, total),
                    )
                    .header(header::CONTENT_LENGTH, len.to_string())
                    .header(header::CONTENT_TYPE, mime)
                    .body(slice)
                    .unwrap();
            }
            None => {
                // Malformed / unsatisfiable range.
                return security_headers(ResponseBuilder::new())
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .body(Vec::new())
                    .unwrap();
            }
        }
    }

    // 5. Full file (200).
    let len = data.len();
    security_headers(ResponseBuilder::new())
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, len.to_string())
        .header(header::CONTENT_TYPE, mime)
        .body(data)
        .unwrap()
}

/// The Tauri-registered handler. Bridges the Tauri `Request`/`Response` types
/// to [`build_vault_response`] by reading the live token + vault root out of
/// `AppState`. Returns `503` when no vault is open (the frontend never builds
/// resource URLs in that state, but the guard keeps the handler total).
fn handle_vault_uri<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: tauri::http::Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let app = ctx.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return ResponseBuilder::new()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Vec::new())
            .unwrap();
    };

    // Snapshot the token + root under their locks (cheap, short hold).
    let (token, root) = {
        let token = state.session_token.lock().unwrap().clone();
        let root = state.vault_root.lock().unwrap().clone();
        (token, root)
    };

    let Some(root) = root else {
        // No vault open: 503 (transient — frontend isn't loading media then).
        return ResponseBuilder::new()
            .status(StatusCode::SERVICE_UNAVAILABLE)
            .body(Vec::new())
            .unwrap();
    };

    let uri = request.uri().to_string();
    let range = request
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    build_vault_response(&uri, range, &token, &root)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();

    // ── Single-instance lock (EH-0006) ───────────────────────────────────
    // MUST be the first plugin: a second launch is terminated by this plugin
    // and its argv/cwd forwarded to the running primary instance via the
    // callback. Desktop-only (the plugin is a no-op on mobile, but we gate it
    // explicitly to keep the dependency off mobile builds).
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, cwd| {
        handle_second_instance(app, argv, cwd);
    }));

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        // ── Navigation & egress policy (EH-0008) ──
        // Registered after `.manage(AppState)` so its on_navigation handler can
        // read the per-scheme allowlist out of state. Denies in-app navigation
        // to remote resources (CVE-2023-2110 hardening), routes http(s) to the
        // OS browser via the opener plugin, and gates non-standard schemes
        // behind a confirm-then-remember dialog.
        .plugin(nav_policy::init())
        // ── jasper-vault:// custom URI protocol (EH-0003) ──
        // Registered after `.manage(AppState)` so the handler can read the
        // session token + vault root out of state. Serves vault files (media,
        // binary) to the webview with token-gated, vault-contained access.
        .register_uri_scheme_protocol(VAULT_SCHEME, handle_vault_uri)
        .setup(|app| {
            // ── Startup reconciliation (EH-0002 / EH-0009) ──
            // Load the global config, prune registry entries whose path is
            // missing/empty/not-a-dir (also dropping their window-state files),
            // and persist the pruned config. Non-fatal: a failure here logs and
            // leaves the in-memory defaults in place so the app still boots.
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
            }
            // ── CLI socket daemon (EH-0006) ──
            // Spawn the socket daemon when the global `cli` flag is set. The
            // flag was just loaded by `startup_reconcile`; `sync_cli_daemon`
            // reads it out of `AppState` and spawns if needed. Best-effort.
            let cli_enabled = app
                .try_state::<AppState>()
                .map(|s| s.config.lock().unwrap().cli)
                .unwrap_or(false);
            sync_cli_daemon(app.handle(), cli_enabled);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_vault,
            read_vault_tree,
            read_file,
            get_file_stat,
            get_vault_fs_info,
            write_file,
            create_note,
            create_folder,
            rename_entry,
            delete_entry,
            render_markdown,
            get_settings,
            set_settings,
            get_vault_config,
            set_vault_config,
            save_vault_config,
            get_hotkeys,
            set_hotkeys,
            save_hotkeys,
            search_vault,
            get_backlinks,
            get_graph_edges,
            get_file_metadata,
            add_vault,
            remove_vault,
            list_vaults,
            open_vault,
            close_vault,
            get_resource_prefix,
            set_cli_enabled,
            cli_server::register_cli
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

/// Handle a second-instance launch (EH-0006 single-instance callback). The
/// second instance is already terminated by the plugin; we get its `argv`/`cwd`
/// here and dispatch them against the running primary instance, then focus the
/// main window so the user sees the result. Same dispatch funnel the socket
/// daemon uses, so behavior can't drift between the two entry paths.
fn handle_second_instance<R: Runtime>(app: &tauri::AppHandle<R>, argv: Vec<String>, cwd: String) {
    use cli_server::AppEmitter;
    // Best-effort focus first so the dispatched event lands in a visible window.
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
    let active_id = state.active_vault_id.lock().unwrap().clone();
    // A second-instance launch is never interactive (no TTY), so tty=false.
    let request = cli::parse_cli_args(&argv, false);
    let outcome = cli::dispatch_request(&cfg, &request, &cwd, active_id.as_deref());
    if let cli::DispatchOutcome::Events(events) = outcome {
        let emitter = AppEmitter::new(app.clone());
        for (name, payload) in &events {
            cli::CliEmitter::emit(&emitter, name, payload);
        }
    }
}

/// Startup reconciliation: load `jasper.json`, drop registry entries whose path
/// no longer resolves to an existing directory, remove their window-state files,
/// persist the pruned config into `AppState`, and keep the mirror there.
///
/// Non-fatal on any error: logs and falls back to the default config. Orphan
/// `<userData>/Partitions/` scanning is a multi-window concern and is deferred.
fn startup_reconcile(app: &AppHandle) -> Result<(), SettingsError> {
    let mut cfg = load_global(app)?;

    // Prune stale/missing/empty/non-dir paths via the pure helper.
    let stale = config::prune_missing(&mut cfg);

    for id in &stale {
        // Best-effort window-state cleanup.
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

    // Mirror into AppState for command handlers.
    if let Some(state) = app.try_state::<AppState>() {
        *state.config.lock().unwrap() = cfg;
    }
    Ok(())
}

/// Best-effort one-time lift of pre-card global appearance values
/// (`accent_color`/`font_size`) from `jasper.json` or the legacy `settings.json`,
/// so the first-opened vault's `.jasper/appearance.json` preserves the user's
/// existing look. Returns `None` when nothing legacy is found (caller then
/// seeds with hardcoded Rust defaults).
///
/// Reads the raw JSON (ignoring unknown keys) rather than deserializing into
/// `GlobalConfig`, because those appearance fields are no longer on the struct.
fn legacy_appearance_map(app: &AppHandle) -> Option<serde_json::Map<String, serde_json::Value>> {
    use serde_json::Value;
    let dir = app.path().app_config_dir().ok()?;
    let candidates = [dir.join("jasper.json"), dir.join("settings.json")];
    for path in candidates {
        let Ok(raw) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let accent = v.get("accent_color").filter(|v| !v.is_null()).cloned();
        let font = v.get("font_size").filter(|v| !v.is_null()).cloned();
        if accent.is_some() || font.is_some() {
            let mut m = serde_json::Map::new();
            if let Some(a) = accent {
                m.insert("accent_color".into(), a);
            }
            if let Some(f) = font {
                m.insert("font_size".into(), f);
            }
            return Some(m);
        }
    }
    None
}

// ── Tests ───────────────────────────────────────────────
// Cross-module coverage of the security funnel, tree read, fsio mutations,
// settings round-trip, parse, search, and the watcher filter. Pure helpers
// are exercised here against temp-disk fixtures; the metadata cache has its
// own suite in [`metadata`].
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    // Unique temp dir, no external crates. Caller removes it.
    fn unique_dir(tag: &str) -> PathBuf {
        // Atomic counter, not just the clock: cargo runs tests in parallel on
        // one pid, and SystemTime nanos can repeat within a tick — two fixtures
        // colliding on one dir made the suite flaky. The counter guarantees
        // every call is unique in-process.
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let uniq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "jasper_{}_{}_{}_{}",
            tag,
            std::process::id(),
            uniq,
            n
        ))
    }

    // Build a small vault fixture; returns its CANONICAL root.
    fn fixture() -> PathBuf {
        let dir = unique_dir("vault");
        fs::create_dir_all(dir.join("Notes")).unwrap();
        fs::write(dir.join("Notes/Welcome.md"), "# hi").unwrap();
        fs::write(dir.join("root.md"), "x").unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::write(dir.join(".hidden/secret.md"), "x").unwrap();
        fs::write(dir.join(".dotfile"), "x").unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn read_tree_matches_disk_and_skips_hidden() {
        let root = fixture();
        let nodes = read_tree(&root).unwrap();

        // Notes (folder), Notes/Welcome.md, root.md — dotfiles excluded.
        let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
        assert!(names.contains(&"Notes"));
        assert!(names.contains(&"Welcome.md"));
        assert!(names.contains(&"root.md"));
        assert!(!names.iter().any(|n| n.starts_with('.')));
        assert_eq!(nodes.len(), 3, "got {:?}", names);

        let notes = nodes.iter().find(|n| n.name == "Notes").unwrap();
        assert_eq!(notes.kind, "folder");
        assert_eq!(notes.depth, 0);
        assert_eq!(notes.rel_path, "Notes");

        let welcome = nodes.iter().find(|n| n.name == "Welcome.md").unwrap();
        assert_eq!(welcome.kind, "file");
        assert_eq!(welcome.depth, 1);
        assert_eq!(welcome.rel_path, "Notes/Welcome.md");

        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_rejects_absolute_path() {
        let root = fixture();
        let abs = root.join("root.md");
        let r = resolve_in_vault(&root, abs.to_str().unwrap());
        assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_rejects_parent_traversal() {
        let root = fixture();
        let r = resolve_in_vault(&root, "../escape.md");
        assert!(matches!(r, Err(VaultError::InvalidPath(_))), "got {:?}", r);
        // also the sneaky in-the-middle form
        let r2 = resolve_in_vault(&root, "Notes/../../escape.md");
        assert!(
            matches!(r2, Err(VaultError::InvalidPath(_))),
            "got {:?}",
            r2
        );
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn resolve_accepts_normal_in_vault_path() {
        let root = fixture();
        let p = resolve_in_vault(&root, "Notes/Welcome.md").unwrap();
        assert!(p.starts_with(&root));
        assert!(p.ends_with("Welcome.md"));
        fs::remove_dir_all(&root).ok();
    }

    #[cfg(unix)]
    #[test]
    fn resolve_rejects_symlink_escaping_vault() {
        let root = fixture();
        let outside = unique_dir("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("loot.md"), "secret").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();

        let r = resolve_in_vault(&root, "link/loot.md");
        assert!(matches!(r, Err(VaultError::OutsideVault)), "got {:?}", r);

        fs::remove_dir_all(&root).ok();
        fs::remove_dir_all(&outside).ok();
    }

    // ── FS mutations ──
    #[test]
    fn create_note_then_read_roundtrips() {
        let root = fixture();
        let node = create_note_at(&root, "new.md", "hello world", None).unwrap();
        assert_eq!(node.rel_path, "new.md");
        assert_eq!(node.kind, "file");
        assert_eq!(read_file_at(&root, "new.md").unwrap(), "hello world");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_note_on_existing_path_errs() {
        let root = fixture(); // root.md already exists in the fixture
        let r = create_note_at(&root, "root.md", "x", None);
        assert!(matches!(r, Err(VaultError::AlreadyExists)), "got {:?}", r);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_folder_makes_dir() {
        let root = fixture();
        let node = create_folder_at(&root, "Inbox").unwrap();
        assert_eq!(node.kind, "folder");
        assert!(root.join("Inbox").is_dir());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rename_moves_file_on_disk() {
        let root = fixture();
        let res = rename_at(&root, "root.md", "renamed.md").unwrap();
        assert_eq!(res.old_rel, "root.md");
        assert_eq!(res.new_rel, "renamed.md");
        assert!(root.join("renamed.md").exists());
        assert!(!root.join("root.md").exists());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rename_onto_existing_errs() {
        let root = fixture();
        fs::write(root.join("taken.md"), "x").unwrap();
        let r = rename_at(&root, "root.md", "taken.md");
        assert!(matches!(r, Err(VaultError::AlreadyExists)), "got {:?}", r);
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_permanent_removes() {
        let root = fixture();
        delete_at(&root, "root.md", "permanent").unwrap();
        assert!(!root.join("root.md").exists());
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_trash_moves_under_dot_trash() {
        let root = fixture();
        delete_at(&root, "root.md", "trash").unwrap();
        assert!(!root.join("root.md").exists());
        assert!(root.join(".trash/root.md").exists());
        let names: Vec<String> = read_tree(&root)
            .unwrap()
            .into_iter()
            .map(|n| n.name)
            .collect();
        assert!(!names.iter().any(|n| n == "root.md"));
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn write_file_requires_existing_and_rejects_escape() {
        let root = fixture();
        assert!(matches!(
            write_file_at(&root, "nope.md", "x", None),
            Err(VaultError::NotFound)
        ));
        assert!(matches!(
            delete_at(&root, "../etc/passwd", "permanent"),
            Err(VaultError::InvalidPath(_))
        ));
        fs::remove_dir_all(&root).ok();
    }

    // ── mtime preservation on save (EH-0009 applyWriteOptions parity) ──
    #[test]
    fn write_with_some_mtime_restores_it() {
        let root = fixture();
        // root.md exists in the fixture. Pin an unmistakable fixed mtime.
        let pinned = 1_600_000_000_000u128; // 2020-09-17 in ms
        write_file_at(&root, "root.md", "pinned", Some(pinned)).unwrap();
        let st = fsio::stat_at(&root, "root.md").unwrap();
        assert_eq!(st.mtime_ms, pinned, "mtime should be the pinned value");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn write_with_none_mtime_uses_now() {
        let root = fixture();
        let before = now_ms() as u128;
        write_file_at(&root, "root.md", "fresh", None).unwrap();
        let st = fsio::stat_at(&root, "root.md").unwrap();
        assert!(
            st.mtime_ms >= before,
            "None mtime should be ~now: before={before}, got {st:?}"
        );
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_note_with_some_mtime_restores_it() {
        let root = fixture();
        let pinned = 1_500_000_000_000u128; // 2017-07-14 in ms
        create_note_at(&root, "pinned.md", "x", Some(pinned)).unwrap();
        let st = fsio::stat_at(&root, "pinned.md").unwrap();
        assert_eq!(st.mtime_ms, pinned);
        fs::remove_dir_all(&root).ok();
    }

    // ── case-insensitivity probe (EH-0009 testInsensitive parity) ──
    #[test]
    fn probe_case_insensitive_cleans_up_and_returns_platform_value() {
        let root = fixture();
        let result = fsio::probe_case_insensitive(&root);
        // macOS/Windows are case-insensitive; Linux (typical ext4) is not.
        // The contract we assert: the probe file is always removed and the
        // call never panics, returning the platform-expected value.
        #[cfg(target_os = "macos")]
        assert!(result, "macOS APFS should be case-insensitive");
        #[cfg(all(unix, not(target_os = "macos")))]
        assert!(!result, "Linux ext4 should be case-sensitive");
        #[cfg(windows)]
        assert!(result, "Windows NTFS should be case-insensitive");

        // No probe file left behind (it starts with .JASPERCASETEST-).
        let leftover: Vec<_> = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with(".JASPERCASETEST-")
            })
            .collect();
        assert!(
            leftover.is_empty(),
            "probe file not cleaned up: {leftover:?}"
        );
        fs::remove_dir_all(&root).ok();
    }

    // ── Markdown parse module ──
    #[test]
    fn parse_extract_links_and_tags() {
        let md = "# Heading\n\nSome text [[Welcome]] and [[Notes/Other|Other]]\n\nA list:\n- item #tag1\n- another #tag2\n\n`[[not-a-link]]` #not-a-tag-in-code\n\n[[Unfinished";
        let meta = parse::extract(md);
        assert!(
            meta.wikilinks.contains(&"Welcome".to_owned()),
            "expected Welcome in wikilinks; got {:?}",
            meta.wikilinks
        );
        assert!(
            meta.wikilinks.contains(&"Notes/Other".to_owned()),
            "expected Notes/Other in wikilinks; got {:?}",
            meta.wikilinks
        );
        assert!(
            meta.tags.contains(&"tag1".to_owned()),
            "expected tag1 in tags; got {:?}",
            meta.tags
        );
        assert!(
            meta.tags.contains(&"tag2".to_owned()),
            "expected tag2 in tags; got {:?}",
            meta.tags
        );
    }

    #[test]
    fn parse_render_heading_list_wikilink() {
        let md = "# Hello\n\n- item one\n- item two\n\n[[Welcome]]";
        let html = parse::render(md, |target| {
            if target == "Welcome" {
                Some("Notes/Welcome.md".to_owned())
            } else {
                None
            }
        });
        assert!(html.contains("<h1>"), "expected <h1>; got: {}", html);
        assert!(html.contains("<li>"), "expected <li>; got: {}", html);
        assert!(
            html.contains("href=\"Notes/Welcome.md\""),
            "expected resolved wikilink href; got: {}",
            html
        );
    }

    #[test]
    fn parse_render_unresolved_wikilink() {
        let md = "[[Nonexistent]]";
        let html = parse::render(md, |_| None);
        assert!(
            html.contains("data-wikilink=\"Nonexistent\""),
            "expected data-wikilink attr for unresolved link; got: {}",
            html
        );
        assert!(
            html.contains("wikilink-unresolved"),
            "expected wikilink-unresolved class; got: {}",
            html
        );
    }

    // ── Watcher batch filtering ──
    #[test]
    fn coalescing_suppresses_echo_paths_in_batch() {
        let now = Instant::now();

        let expired_time = now
            .checked_sub(ECHO_WINDOW + Duration::from_millis(100))
            .unwrap_or(now);
        let recently_written = vec![
            ("Notes/app-written.md".to_owned(), now),
            ("Notes/expired.md".to_owned(), expired_time),
        ];

        let batch: Vec<(&'static str, String)> = vec![
            ("modified", "Notes/app-written.md".to_owned()),
            ("modified", "Notes/app-written.md".to_owned()),
            ("modified", "Notes/external.md".to_owned()),
            ("created", ".jasper-tmp-abc".to_owned()),
            ("modified", "Notes/expired.md".to_owned()),
        ];

        let emitted = filter_watcher_batch(&batch, &recently_written, now);

        assert!(
            emitted.iter().all(|(_, p)| p != "Notes/app-written.md"),
            "fresh echo path should be fully suppressed; got {:?}",
            emitted
        );
        let ext_count = emitted
            .iter()
            .filter(|(_, p)| p == "Notes/external.md")
            .count();
        assert_eq!(
            ext_count, 1,
            "external.md should emit once; got {:?}",
            emitted
        );
        assert!(
            emitted.iter().all(|(_, p)| !p.starts_with('.')),
            "hidden path should be dropped; got {:?}",
            emitted
        );
        let expired_count = emitted
            .iter()
            .filter(|(_, p)| p == "Notes/expired.md")
            .count();
        assert_eq!(
            expired_count, 1,
            "expired echo entry should pass through; got {:?}",
            emitted
        );
    }

    // ── Settings serialisation ──
    #[test]
    fn settings_serialize_round_trip() {
        let original = Settings {
            insider: true,
            vault_path: "/tmp/my_vault".to_owned(),
            ..Default::default()
        };
        let json = serde_json::to_string(&original).expect("serialize");
        assert!(json.contains("/tmp/my_vault"), "vault_path present: {json}");
        assert!(json.contains("insider"), "insider flag present: {json}");
        // Appearance is per-vault now — it must not appear in the global file.
        assert!(!json.contains("accent_color"), "no appearance: {json}");

        let parsed: Settings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, original);
    }

    #[test]
    fn settings_forward_compat_missing_key() {
        let partial = r##"{"insider": true}"##;
        let s: Settings = serde_json::from_str(partial).expect("deserialize partial");
        assert!(s.insider);
        assert!(!s.update_disabled);
        assert_eq!(s.vault_path, "");
    }

    #[test]
    fn settings_save_load_with_tempfile() {
        let dir = unique_dir("settings");
        std::fs::create_dir_all(&dir).unwrap();
        let settings_file = dir.join("settings.json");

        let settings = Settings {
            disable_gpu: true,
            vault_path: "/Users/test/vault".to_owned(),
            ..Default::default()
        };
        let json = serde_json::to_string_pretty(&settings).unwrap();
        let tmp = settings_file.with_extension("json.tmp");
        std::fs::write(&tmp, &json).unwrap();
        std::fs::rename(&tmp, &settings_file).unwrap();

        let raw = std::fs::read_to_string(&settings_file).unwrap();
        let loaded: Settings = serde_json::from_str(&raw).unwrap();
        assert_eq!(loaded, settings);

        std::fs::remove_dir_all(&dir).ok();
    }

    // ── Per-vault config file classifier (hot-reload, EH-0015 §2) ──
    #[test]
    fn is_config_file_matches_exact_config_paths() {
        assert!(is_config_file(".jasper/app.json"));
        assert!(is_config_file(".jasper/appearance.json"));
    }

    #[test]
    fn is_config_file_rejects_non_config_paths() {
        // Other .jasper files and plugin data are NOT hot-reload targets.
        assert!(!is_config_file(".jasper/workspace.json"));
        assert!(!is_config_file(".jasper/community-plugins.json"));
        assert!(!is_config_file(".jasper/plugins/dataview/data.json"));
        assert!(!is_config_file(".jasper/snippets/dark.css"));
        // hotkeys.json is excluded too: vault_config::load doesn't read it yet,
        // so treating it as hot-reload-triggering would be a pure no-op.
        assert!(!is_config_file(".jasper/hotkeys.json"));
        // Regular vault files.
        assert!(!is_config_file("Notes/Welcome.md"));
        assert!(!is_config_file("app.json")); // not under .jasper/
        assert!(!is_config_file(""));
    }

    // ═════════════════════════════════════════════════════════════════
    // jasper-vault:// protocol handler (EH-0003)
    // ═════════════════════════════════════════════════════════════════
    //
    // The handler's resolution logic lives in [`build_vault_response`], a pure
    // fn of (uri, range, token, root) → Response, so it tests without a Tauri
    // runtime. These cover the TODO §3 acceptance matrix: token gate,
    // CVE-2023-2110 path-traversal guardrail, 404, and HTTP Range/206.

    const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef";

    // Small helper: a canonical temp vault with one image + one text file.
    fn vault_with_image() -> PathBuf {
        let root = unique_dir("vault_uri");
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join("pic.png"),
            b"PNG_BODY_100_BYTES_______________________________",
        )
        .unwrap();
        fs::write(root.join("note.md"), b"# hello").unwrap();
        // canonicalize so resolve_in_vault's prefix check passes.
        root.canonicalize().unwrap()
    }

    fn status(res: &Response<Vec<u8>>) -> u16 {
        res.status().as_u16()
    }

    #[test]
    fn vault_uri_rel_path_parses_token_and_decodes_path() {
        let (token, path) =
            vault_uri_rel_path("jasper-vault://abc/Notes/a%20b.png?mtime=123").unwrap();
        assert_eq!(token, "abc");
        assert_eq!(path, "Notes/a b.png"); // %20 decoded, query dropped
    }

    #[test]
    fn vault_uri_rel_path_drops_fragment() {
        let (token, path) = vault_uri_rel_path("jasper-vault://tok/x.md#frag").unwrap();
        assert_eq!(token, "tok");
        assert_eq!(path, "x.md");
    }

    #[test]
    fn vault_uri_rel_path_rejects_no_path() {
        // Token but no trailing path segment.
        assert!(vault_uri_rel_path("jasper-vault://tok").is_none());
    }

    #[test]
    fn vault_uri_rel_path_rejects_wrong_scheme() {
        assert!(vault_uri_rel_path("http://tok/x.png").is_none());
    }

    #[test]
    fn build_response_serves_file_on_valid_token() {
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 200);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png"
        );
        // Security headers always present.
        assert_eq!(
            res.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "*"
        );
        assert_eq!(res.headers().get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
        assert_eq!(res.headers().get(header::ACCEPT_RANGES).unwrap(), "bytes");
        assert!(!res.body().is_empty());
    }

    #[test]
    fn build_response_rejects_wrong_token_with_403() {
        let root = vault_with_image();
        let uri = "jasper-vault://WRONGTOKEN/pic.png".to_string();
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 403);
        // 403 must NOT leak the body / confirm the file exists.
        assert!(res.body().is_empty());
    }

    #[test]
    fn build_response_rejects_traversal_with_400() {
        // CVE-2023-2110 guardrail: ../ must not escape the vault.
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/../../../etc/passwd");
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 400);
    }

    #[test]
    fn build_response_rejects_absolute_path_with_400() {
        let root = vault_with_image();
        // An absolute path is not a valid vault-relative component. `%2F`
        // percent-decodes to '/', so the rel-path becomes `/etc/passwd` — an
        // absolute path that resolve_in_vault refuses outright (before any FS
        // touch). This is the CVE-2023-2110 "app://local/<abs>" guardrail.
        let uri = format!("jasper-vault://{TEST_TOKEN}/%2Fetc%2Fpasswd");
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 400);
    }

    #[test]
    fn build_response_404_for_missing_file() {
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/nope.png");
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 404);
        assert!(res.body().is_empty());
    }

    #[test]
    fn build_response_serves_partial_range_206() {
        // Make a deterministic 100-byte file so range math is exact.
        let root = unique_dir("vault_range");
        fs::create_dir_all(&root).unwrap();
        let body: Vec<u8> = (0..100u8).collect();
        fs::write(root.join("data.bin"), &body).unwrap();
        let root = root.canonicalize().unwrap();

        let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
        let res = build_vault_response(&uri, Some("bytes=0-9"), TEST_TOKEN, &root);
        assert_eq!(status(&res), 206);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 0-9/100"
        );
        assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "10");
        assert_eq!(res.body(), &(0..10u8).collect::<Vec<u8>>());
    }

    #[test]
    fn build_response_serves_open_ended_range_206() {
        let root = unique_dir("vault_range2");
        fs::create_dir_all(&root).unwrap();
        let body: Vec<u8> = (0..100u8).collect();
        fs::write(root.join("data.bin"), &body).unwrap();
        let root = root.canonicalize().unwrap();

        let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
        let res = build_vault_response(&uri, Some("bytes=10-"), TEST_TOKEN, &root);
        assert_eq!(status(&res), 206);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 10-99/100"
        );
        assert_eq!(res.body().len(), 90);
    }

    #[test]
    fn build_response_serves_suffix_range_206() {
        let root = unique_dir("vault_range3");
        fs::create_dir_all(&root).unwrap();
        let body: Vec<u8> = (0..100u8).collect();
        fs::write(root.join("data.bin"), &body).unwrap();
        let root = root.canonicalize().unwrap();

        let uri = format!("jasper-vault://{TEST_TOKEN}/data.bin");
        // Last 5 bytes.
        let res = build_vault_response(&uri, Some("bytes=-5"), TEST_TOKEN, &root);
        assert_eq!(status(&res), 206);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 95-99/100"
        );
        assert_eq!(res.body(), &(95..100u8).collect::<Vec<u8>>());
    }

    #[test]
    fn build_response_malformed_range_is_416() {
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
        let res = build_vault_response(&uri, Some("bytes=abc"), TEST_TOKEN, &root);
        assert_eq!(status(&res), 416);
        assert!(res.body().is_empty());
    }

    #[test]
    fn build_response_range_past_eof_is_416() {
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png");
        // Start beyond the (small) file.
        let res = build_vault_response(&uri, Some("bytes=999999-"), TEST_TOKEN, &root);
        assert_eq!(status(&res), 416);
    }

    #[test]
    fn build_response_strips_query_and_fragment_before_resolve() {
        let root = vault_with_image();
        let uri = format!("jasper-vault://{TEST_TOKEN}/pic.png?mtime=42#x");
        let res = build_vault_response(&uri, None, TEST_TOKEN, &root);
        assert_eq!(status(&res), 200);
    }

    #[test]
    fn mime_for_ext_covers_common_embeds() {
        assert_eq!(mime_for_ext("a.png"), "image/png");
        assert_eq!(mime_for_ext("a.JPG"), "image/jpeg"); // case-insensitive
        assert_eq!(mime_for_ext("song.mp3"), "audio/mpeg");
        assert_eq!(mime_for_ext("clip.mp4"), "video/mp4");
        assert_eq!(mime_for_ext("doc.pdf"), "application/pdf");
        assert_eq!(mime_for_ext("note.md"), "text/markdown; charset=utf-8");
        assert_eq!(mime_for_ext("noext"), "application/octet-stream");
    }

    #[test]
    fn mime_for_ext_dotless_name_matching_a_known_token_is_not_misidentified() {
        // A vault-root file with no extension at all must fall through to the
        // default, even if its bare name happens to equal a known token —
        // there's no dot, so there's no extension to match on.
        assert_eq!(mime_for_ext("pdf"), "application/octet-stream");
        assert_eq!(mime_for_ext("png"), "application/octet-stream");
        // A dot in a DIRECTORY segment (but not the filename) must not leak
        // through either.
        assert_eq!(mime_for_ext("notes.old/pdf"), "application/octet-stream");
        // A trailing dot with nothing after it has an empty extension.
        assert_eq!(mime_for_ext("file."), "application/octet-stream");
    }

    #[test]
    fn parse_byte_range_closed_interval() {
        let r = parse_byte_range("bytes=0-9", 100).unwrap();
        assert_eq!(r, ByteRange { start: 0, end: 9 });
    }

    #[test]
    fn parse_byte_range_clamps_end_past_eof() {
        // RFC 7233: end beyond total is served to EOF, not an error.
        let r = parse_byte_range("bytes=10-1000", 100).unwrap();
        assert_eq!(r, ByteRange { start: 10, end: 99 });
    }

    #[test]
    fn parse_byte_range_suffix() {
        let r = parse_byte_range("bytes=-20", 100).unwrap();
        assert_eq!(r, ByteRange { start: 80, end: 99 });
    }

    #[test]
    fn parse_byte_range_rejects_garbage() {
        assert!(parse_byte_range("bytes=abc", 100).is_none());
        assert!(parse_byte_range("bytes=-", 100).is_none());
        assert!(parse_byte_range("items=0-9", 100).is_none()); // wrong unit
                                                               // start > end
        assert!(parse_byte_range("bytes=50-40", 100).is_none());
    }

    #[test]
    fn percent_decode_path_handles_spaces_and_unicode() {
        assert_eq!(percent_decode_path("a%20b.png"), "a b.png");
        assert_eq!(percent_decode_path("caf%C3%A9.md"), "café.md");
        // Non-% passes through unchanged.
        assert_eq!(percent_decode_path("plain/note.md"), "plain/note.md");
        // Incomplete escape is left literal (not an error).
        assert_eq!(percent_decode_path("a%2"), "a%2");
    }

    #[test]
    fn new_session_token_is_32_lowercase_hex_and_unique() {
        let a = new_session_token();
        let b = new_session_token();
        assert_eq!(a.len(), 32, "token must be 32 hex chars");
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "token must be lowercase hex: {a}"
        );
        assert_ne!(a, b, "consecutive tokens must differ (CSPRNG)");
    }
}
