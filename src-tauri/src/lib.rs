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

mod config;
mod fsio;
pub mod metadata;
pub mod parse;
pub mod search;
mod security;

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
    atomic_write, create_folder_at, create_note_at, delete_at, read_file_at, read_tree, rename_at,
    write_file_at, RenameResult, VaultError,
};
pub use metadata::{MetadataCache, RewriteReport};
pub use parse::DocMeta;
pub use search::{ParsedQuery, SearchHit};
pub use security::{node_for, rel_of, resolve_in_vault, FileNode};

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify_debouncer_full::{
    new_debouncer, notify::RecursiveMode, notify::Watcher, DebounceEventResult,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

// ── Watcher ─────────────────────────────────────────────
/// Payload emitted to the frontend for every debounced FS event.
#[derive(Debug, Clone, Serialize)]
pub struct FsChangedPayload {
    pub kind: &'static str, // "created" | "modified" | "removed" | "renamed" | "other"
    pub rel_path: String,   // forward-slashed, relative to vault root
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
            // Build (kind, rel_path) pairs for all events in the batch.
            let mut raw_batch: Vec<(&'static str, String)> = Vec::new();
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
                    raw_batch.push((kind, rel_path));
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
}

/// Events within this window after an app-write are treated as echoes and dropped.
const ECHO_WINDOW: Duration = Duration::from_secs(2);

impl Default for AppState {
    fn default() -> Self {
        Self {
            vault_root: Mutex::new(None),
            watcher: Mutex::new(None),
            recently_written: Arc::new(Mutex::new(Vec::new())),
            cache: Arc::new(Mutex::new(MetadataCache::default())),
            config: Mutex::new(GlobalConfig::default()),
            active_vault_id: Mutex::new(None),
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

/// Record a vault-relative path as recently written so the watcher skips the echo.
fn record_write(state: &State<AppState>, rel: &str) {
    let mut rw = state.recently_written.lock().unwrap();
    // Remove any stale entry for the same path before re-inserting.
    rw.retain(|(p, _)| p != rel);
    rw.push((rel.to_owned(), Instant::now()));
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

    // Retarget the watcher: drop the old one (stops watching previous root)
    // and spin up a new debounced watcher on the new root, sharing the cache.
    let rw_arc = Arc::clone(&state.recently_written);
    let cache_arc = Arc::clone(&state.cache);
    let new_watcher = start_vault_watcher(canonical.clone(), app.clone(), rw_arc, cache_arc);
    {
        let mut w = state.watcher.lock().unwrap();
        *w = new_watcher; // old watcher dropped here, watch stopped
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

/// Close the currently-open vault (single-window today): mark it `open=false`
/// in the registry and persist. No-op if nothing is open.
#[tauri::command]
fn close_vault(state: State<AppState>, app: AppHandle) -> Result<(), SettingsError> {
    let id_opt = state.active_vault_id.lock().unwrap().clone();
    if let Some(id) = id_opt {
        let mut cfg = state.config.lock().unwrap();
        if let Some(entry) = cfg.vaults.get_mut(&id) {
            entry.open = false;
        }
        save_global(&app, &cfg)?;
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

#[tauri::command]
fn write_file(rel: String, contents: String, state: State<AppState>) -> Result<(), VaultError> {
    with_root(&state, |root| write_file_at(root, &rel, &contents))?;
    record_write(&state, &rel);
    Ok(())
}

#[tauri::command]
fn create_note(
    rel: String,
    contents: String,
    state: State<AppState>,
) -> Result<FileNode, VaultError> {
    let node = with_root(&state, |root| create_note_at(root, &rel, &contents))?;
    record_write(&state, &rel);
    Ok(node)
}

#[tauri::command]
fn create_folder(rel: String, state: State<AppState>) -> Result<FileNode, VaultError> {
    let node = with_root(&state, |root| create_folder_at(root, &rel))?;
    record_write(&state, &rel);
    Ok(node)
}

/// Rename or move an entry. When `update_links` is true (default), also
/// rewrites `[[wikilinks]]` across the vault that pointed at the old name;
/// the count is returned in [`RenameResultWithLinks::links_rewritten`].
#[tauri::command]
fn rename_entry(
    from: String,
    to: String,
    update_links: Option<bool>,
    state: State<AppState>,
) -> Result<RenameResultWithLinks, VaultError> {
    let do_rewrite = update_links.unwrap_or(true);
    let res = with_root(&state, |root| rename_at(root, &from, &to))?;

    let links_rewritten = if do_rewrite {
        with_root(&state, |root| {
            metadata::rewrite_links(root, &res.old_rel, &res.new_rel).map_err(|e| match e {
                metadata::RewriteError::Io(m) => VaultError::Io(m),
            })
        })?
        .links_touched
    } else {
        0
    };

    // Record both the old path (removed) and the new path (created) as app-originated.
    record_write(&state, &from);
    record_write(&state, &to);
    // Touch every file whose links we rewrote so the watcher doesn't echo them,
    // and reindex those files in the cache so backlinks stay consistent.
    if links_rewritten > 0 {
        if let Ok(refs) = with_root(&state, |root| {
            metadata::files_referencing(root, &res.old_rel, &res.new_rel)
        }) {
            let cache = Arc::clone(&state.cache);
            for rel in &refs {
                record_write(&state, rel);
                if let Ok(root) = state
                    .vault_root
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|r| r.clone())
                    .ok_or(VaultError::NoVault)
                {
                    let mut c = cache.lock().unwrap();
                    let _ = c.index_path(&root, rel);
                }
            }
        }
    }
    Ok(RenameResultWithLinks {
        old_rel: res.old_rel,
        new_rel: res.new_rel,
        links_rewritten,
    })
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
    with_root(&state, |root| delete_at(root, &rel, &mode))?;
    record_write(&state, &rel);
    Ok(())
}

// ── Settings commands (EH-0009) ─────────────────────────
/// Return the current in-memory global config (single source of truth). The
/// startup reconcile populated it from `jasper.json`; registry commands keep
/// it in sync. Frontends that only care about appearance read
/// `accent_color`/`font_size`/`vault_path` from this object.
#[tauri::command]
fn get_settings(state: State<AppState>) -> Result<Settings, SettingsError> {
    Ok(state.config.lock().unwrap().clone())
}

/// Persist global settings, **merged** with the existing registry so a full
/// appearance object from the frontend can never clobber the vault map. Only
/// the appearance/convenience fields are taken from `settings`; the registry
/// and global flags already in `state.config` are preserved.
#[tauri::command]
fn set_settings(
    app: AppHandle,
    settings: Settings,
    state: State<AppState>,
) -> Result<(), SettingsError> {
    let mut cfg = state.config.lock().unwrap();
    cfg.accent_color = settings.accent_color;
    cfg.font_size = settings.font_size;
    cfg.vault_path = settings.vault_path;
    save_global(&app, &cfg)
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

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::default())
        .setup(|app| {
            // ── Startup reconciliation (EH-0002 / EH-0009) ──
            // Load the global config, prune registry entries whose path is
            // missing/empty/not-a-dir (also dropping their window-state files),
            // and persist the pruned config. Non-fatal: a failure here logs and
            // leaves the in-memory defaults in place so the app still boots.
            if let Err(e) = startup_reconcile(app.handle()) {
                eprintln!("[startup] config reconcile failed: {e:?}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_vault,
            read_vault_tree,
            read_file,
            write_file,
            create_note,
            create_folder,
            rename_entry,
            delete_entry,
            render_markdown,
            get_settings,
            set_settings,
            search_vault,
            get_backlinks,
            get_graph_edges,
            get_file_metadata,
            add_vault,
            remove_vault,
            list_vaults,
            open_vault,
            close_vault
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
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
        let node = create_note_at(&root, "new.md", "hello world").unwrap();
        assert_eq!(node.rel_path, "new.md");
        assert_eq!(node.kind, "file");
        assert_eq!(read_file_at(&root, "new.md").unwrap(), "hello world");
        fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn create_note_on_existing_path_errs() {
        let root = fixture(); // root.md already exists in the fixture
        let r = create_note_at(&root, "root.md", "x");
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
            write_file_at(&root, "nope.md", "x"),
            Err(VaultError::NotFound)
        ));
        assert!(matches!(
            delete_at(&root, "../etc/passwd", "permanent"),
            Err(VaultError::InvalidPath(_))
        ));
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
            accent_color: "#ff0000".to_owned(),
            font_size: 18,
            vault_path: "/tmp/my_vault".to_owned(),
            ..Default::default()
        };
        let json = serde_json::to_string(&original).expect("serialize");
        assert!(
            json.contains("#ff0000"),
            "accent_color present in JSON: {json}"
        );
        assert!(json.contains("18"), "font_size present in JSON: {json}");

        let parsed: Settings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(parsed, original);
    }

    #[test]
    fn settings_forward_compat_missing_key() {
        let partial = r##"{"accent_color": "#123456"}"##;
        let s: Settings = serde_json::from_str(partial).expect("deserialize partial");
        assert_eq!(s.accent_color, "#123456");
        assert_eq!(s.font_size, Settings::default_font_size());
        assert_eq!(s.vault_path, "");
    }

    #[test]
    fn settings_save_load_with_tempfile() {
        let dir = unique_dir("settings");
        std::fs::create_dir_all(&dir).unwrap();
        let settings_file = dir.join("settings.json");

        let settings = Settings {
            accent_color: "#abcdef".to_owned(),
            font_size: 20,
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
}
