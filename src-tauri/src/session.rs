//! Per-window vault sessions.
//!
//! Each top-level window owns at most one open vault (Obsidian's model). Its
//! per-vault state (identity, cache, watcher, mutation worker, active configs)
//! lives in a [`VaultSession`] keyed by the window's label in
//! [`AppState`]. Floating pop-out windows alias to the window that spawned
//! them and share its session for as long as it shows the same vault
//! (`popouts.rs`).
//!
//! Security: the session a command runs against is chosen from the calling
//! webview's label as Tauri reports it (set in Rust when the window is built),
//! never from a JS argument, so a window cannot address another window's
//! vault root, session token, cache, or mutation worker. The
//! `jasper-vault://` handler resolves the session the same way, so a media URL
//! minted in one window does not resolve in another.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

use tauri::ipc::{CommandArg, CommandItem, InvokeError};
use tauri::{Emitter, EventTarget, Manager, Runtime};

use crate::popouts::{is_popout, Popouts};
use crate::{
    cli_server, external_open, hotkeys, indexer, workspace, FsioWorker, GlobalConfig,
    MetadataCache, VaultIdentity, WatcherHandle,
};

type JsonMap = serde_json::Map<String, serde_json::Value>;

/// Everything that belongs to ONE open vault in ONE window.
pub struct VaultSession {
    /// Label of the window that owns this session (never a floating alias).
    pub(crate) label: String,
    /// Identity (root, token, id, case-insensitivity) behind ONE lock so a
    /// vault switch is a single atomic publish: the protocol handler can never
    /// observe a new session token paired with the previous vault's root
    /// (EH review #12). Published as the LAST step of opening; cleared on
    /// teardown.
    pub(crate) identity: Mutex<Option<VaultIdentity>>,
    pub(crate) watcher: Mutex<Option<WatcherHandle>>,
    pub(crate) recently_written: Arc<Mutex<Vec<(String, Instant)>>>,
    /// `RwLock`: read-only consumers share a read guard via `with_cache_read`;
    /// writers take the write guard via `with_cache` (F10).
    pub(crate) cache: Arc<RwLock<MetadataCache>>,
    /// Generation/progress of the background index build for this session.
    pub(crate) index: Arc<indexer::IndexStatus>,
    /// Every vault file (notes, canvases, attachments) for link resolution,
    /// so render/click stop walking the disk per call. Invalidated by
    /// `run_mutation` and the watcher; keyed by root so a vault switch can't
    /// serve the previous vault's list.
    pub(crate) file_index: Arc<jasper_core::file_index::FileIndex>,
    /// Number of the window's newest vault search; an older one stops.
    pub(crate) search_seq: std::sync::atomic::AtomicU64,
    /// The process-wide registry/settings, shared by every session. Here so
    /// per-vault code can read the registry without a second handle.
    pub(crate) config: Arc<Mutex<GlobalConfig>>,
    pub(crate) mutator: Mutex<Option<FsioWorker>>,
    pub(crate) active_vault_config: Arc<Mutex<JsonMap>>,
    /// `set_vault_config` edits not yet flushed (see `pending_config`). Lock
    /// AFTER `active_vault_config`, never before.
    pub(crate) pending_vault_config: Arc<Mutex<JsonMap>>,
    pub(crate) active_hotkeys: Arc<Mutex<hotkeys::HotkeyMap>>,
    pub(crate) active_workspace: Arc<Mutex<workspace::WorkspaceState>>,
    /// `.jasper/types.json` property->widget-type registry (EH-0006).
    pub(crate) active_types_config: Arc<Mutex<JsonMap>>,
    /// Picked import source and the running import, if any.
    pub(crate) import: crate::import_bridge::ImportSlots,
    /// Picked export destination and the running export, if any.
    pub(crate) export: crate::export_bridge::ExportSlots,
    /// Jasper Publish state for this vault (picked output dir, cancel token,
    /// preview server). Per session so one window's publish run or preview
    /// never acts on another window's vault.
    pub(crate) publish: crate::publish::PublishSlots,
    /// Held for each load-edit-save of `.jasper/core-plugins.json`
    /// (`plugins::update_core_plugins`).
    pub(crate) core_plugins_lock: Mutex<()>,
    /// Addresses plugins reached in this vault, and unsaved answers. Replaced,
    /// not emptied, on teardown: a request still running keeps its own.
    plugin_net: Mutex<Arc<crate::plugin_net::NetSession>>,
    /// Subprocesses spawned by plugins in this vault. Stopped and replaced on teardown.
    plugin_exec: Mutex<Arc<crate::plugin_exec::ExecSession>>,
    /// Scoped outside-vault capability handles minted via native pickers.
    plugin_fs: Mutex<Arc<crate::plugin_fs_handles::PluginFsHandles>>,
    /// Unforgeable capability tokens for isolated Worker-runtime Jasper plugins.
    plugin_tokens: Mutex<Arc<crate::plugin_tokens::PluginTokenRegistry>>,
    /// Approved plugin code waiting for the page to load it.
    pub(crate) plugin_scripts: crate::commands::plugin_script::PluginScripts,
    /// Cloud sync for this vault: the background thread, when one is running.
    #[cfg(feature = "sync")]
    pub(crate) sync: crate::sync::cloud::runner::SyncSlots,
}

impl VaultSession {
    pub(crate) fn new(label: impl Into<String>, config: Arc<Mutex<GlobalConfig>>) -> Self {
        Self {
            label: label.into(),
            identity: Mutex::new(None),
            watcher: Mutex::new(None),
            recently_written: Arc::new(Mutex::new(Vec::new())),
            cache: Arc::new(RwLock::new(MetadataCache::default())),
            index: Arc::new(indexer::IndexStatus::default()),
            file_index: Arc::new(jasper_core::file_index::FileIndex::new()),
            search_seq: Default::default(),
            config,
            mutator: Mutex::new(None),
            active_vault_config: Arc::new(Mutex::new(JsonMap::new())),
            pending_vault_config: Arc::new(Mutex::new(JsonMap::new())),
            active_hotkeys: Arc::new(Mutex::new(hotkeys::default_hotkeys())),
            active_workspace: Arc::new(Mutex::new(workspace::WorkspaceState::default_tree())),
            active_types_config: Arc::new(Mutex::new(JsonMap::new())),
            import: Default::default(),
            plugin_scripts: Default::default(),
            export: Default::default(),
            publish: Default::default(),
            core_plugins_lock: Mutex::new(()),
            plugin_net: Default::default(),
            plugin_exec: Default::default(),
            plugin_fs: Default::default(),
            plugin_tokens: Default::default(),
            #[cfg(feature = "sync")]
            sync: Default::default(),
        }
    }

    /// Poison-tolerant: a panic elsewhere shouldn't cascade into every
    /// vault-state read (EH review #11).
    fn identity_guard(&self) -> std::sync::MutexGuard<'_, Option<VaultIdentity>> {
        self.identity.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Vault root, or `None` when no vault is open in this window.
    pub(crate) fn vault_root(&self) -> Option<PathBuf> {
        self.identity_guard().as_ref().map(|i| i.root.clone())
    }

    /// Registry id of this window's vault, or `None`.
    pub(crate) fn active_vault_id(&self) -> Option<String> {
        self.identity_guard().as_ref().map(|i| i.id.clone())
    }

    /// `jasper-vault://` session token of this window's vault, or `None`.
    pub(crate) fn session_token(&self) -> Option<String> {
        self.identity_guard().as_ref().map(|i| i.token.clone())
    }

    /// Root + registry id from one lock read, so the pair is always coherent.
    pub(crate) fn root_and_id(&self) -> Option<(PathBuf, String)> {
        self.identity_guard()
            .as_ref()
            .map(|i| (i.root.clone(), i.id.clone()))
    }

    /// Root + token from one lock read, so the pair is always coherent (#12).
    pub(crate) fn root_and_token(&self) -> Option<(PathBuf, String)> {
        self.identity_guard()
            .as_ref()
            .map(|i| (i.root.clone(), i.token.clone()))
    }

    /// Whether this vault's filesystem is case-insensitive (false if none).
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

    /// True when this window's vault is a temporary "file from outside the
    /// vault" parent folder; its automatic `.jasper/` flushes are skipped.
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
        // The thread may still be in a cycle; with the identity cleared it
        // can no longer write to any vault, and it leaves when it finishes.
        #[cfg(feature = "sync")]
        self.sync.stop();
        self.import.reset();
        self.export.reset();
        self.publish.reset();
        self.reset_plugin_runtime();
    }

    pub(crate) fn reset_plugin_runtime(&self) {
        self.plugin_scripts.clear();
        let old_net =
            std::mem::take(&mut *self.plugin_net.lock().unwrap_or_else(|e| e.into_inner()));
        old_net.streams.abort_all();
        let old_exec =
            std::mem::take(&mut *self.plugin_exec.lock().unwrap_or_else(|e| e.into_inner()));
        old_exec.stop_all();
        self.plugin_fs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.plugin_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    pub(crate) fn plugin_net(&self) -> Arc<crate::plugin_net::NetSession> {
        Arc::clone(&self.plugin_net.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn plugin_exec(&self) -> Arc<crate::plugin_exec::ExecSession> {
        Arc::clone(&self.plugin_exec.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn plugin_fs(&self) -> Arc<crate::plugin_fs_handles::PluginFsHandles> {
        Arc::clone(&self.plugin_fs.lock().unwrap_or_else(|e| e.into_inner()))
    }

    pub(crate) fn plugin_tokens(&self) -> Arc<crate::plugin_tokens::PluginTokenRegistry> {
        Arc::clone(&self.plugin_tokens.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Application state shared across command handlers: the process-wide
/// registry plus one [`VaultSession`] per vault window.
pub struct AppState {
    /// Global registry + settings (`jasper.json`), shared with every session.
    pub(crate) config: Arc<Mutex<GlobalConfig>>,
    /// Owner window label -> session.
    sessions: Mutex<HashMap<String, Arc<VaultSession>>>,
    /// Floating windows: owner, vault, and close handshake.
    pub(crate) popouts: Popouts,
    /// Serializes every vault open, close and switch, and holds the sessions
    /// of destroyed windows until they are torn down (`lifecycle_gate`).
    pub(crate) lifecycle: crate::lifecycle_gate::LifecycleGate,
    /// Set on `RunEvent::ExitRequested`: windows destroyed while quitting keep
    /// their vault's registry `open` flag so the next launch reopens them.
    pub(crate) exiting: AtomicBool,
    /// Windows the app-menu Quit asked to close (`quit.rs`). Each keeps its
    /// vault's `open` flag when destroyed, even while other windows are still
    /// open. Per window, so one that refused (kept unsaved text) is not left
    /// treated as quitting when the user later closes it on purpose: the next
    /// Quit replaces the set.
    quit_requested: Mutex<HashSet<String>>,
    pub(crate) cli_daemon: Mutex<Option<cli_server::CliDaemon>>,
    /// CLI events resolved from this process's OWN argv on a cold start,
    /// pulled once by the frontend (`cli_server::take_pending_cli_events`); a
    /// live emit here would race the webview's JS load and be lost.
    pub(crate) pending_cli_events: Mutex<Vec<(&'static str, String)>>,
    /// OS-originated file opens waiting for their target window's frontend.
    pub(crate) external_open: Mutex<external_open::ExternalOpenQueue>,
    /// `--no-vault` / `JASPER_NO_VAULT=1`: no auto-open, no forced picker.
    pub(crate) no_vault_mode: AtomicBool,
    /// First weekday (0=Sun..6=Sat) the webview resolved from its locale for
    /// `first_day_of_week: "auto"`, so Rust names weeks the same way the UI
    /// previews them. `u32::MAX` until a window reports it.
    pub(crate) locale_first_day: AtomicU32,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            config: Arc::new(Mutex::new(GlobalConfig::default())),
            sessions: Mutex::new(HashMap::new()),
            popouts: Popouts::default(),
            lifecycle: Default::default(),
            exiting: AtomicBool::new(false),
            quit_requested: Mutex::new(HashSet::new()),
            cli_daemon: Mutex::new(None),
            pending_cli_events: Mutex::new(Vec::new()),
            external_open: Mutex::new(external_open::ExternalOpenQueue::default()),
            no_vault_mode: AtomicBool::new(false),
            locale_first_day: AtomicU32::new(u32::MAX),
        }
    }
}

impl AppState {
    /// Record the windows a Quit is closing (replaces any earlier Quit's set).
    #[cfg(target_os = "macos")]
    pub(crate) fn mark_quit_requested(&self, labels: &[String]) {
        let mut set = self
            .quit_requested
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set.clear();
        set.extend(labels.iter().cloned());
    }

    /// Whether Quit asked `label` to close; clears the entry either way.
    pub(crate) fn take_quit_requested(&self, label: &str) -> bool {
        self.quit_requested
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(label)
    }

    fn sessions_guard(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<VaultSession>>> {
        self.sessions.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The owner label for `label` (itself unless it is a floating alias).
    pub(crate) fn owner_label(&self, label: &str) -> String {
        self.popouts
            .owner(label)
            .unwrap_or_else(|| label.to_owned())
    }

    /// The session for window `label`, created empty (no vault) on first use.
    /// A pop-out whose owner has moved on gets an empty one that is not kept,
    /// so its commands answer `NoVault` instead of reaching another vault.
    pub(crate) fn session(&self, label: &str) -> Arc<VaultSession> {
        if is_popout(label) {
            return self
                .popout_session(label)
                .unwrap_or_else(|| Arc::new(VaultSession::new(label, Arc::clone(&self.config))));
        }
        self.sessions_guard()
            .entry(label.to_owned())
            .or_insert_with(|| Arc::new(VaultSession::new(label, Arc::clone(&self.config))))
            .clone()
    }

    /// The owner's session, while it still holds the vault `label` came from.
    fn popout_session(&self, label: &str) -> Option<Arc<VaultSession>> {
        let (owner, token) = self.popouts.binding(label)?;
        let session = self.sessions_guard().get(&owner).cloned()?;
        (token.is_some() && session.session_token() == token).then_some(session)
    }

    /// The session for window `label` if one exists. Never creates one, so
    /// read-only paths (the media protocol) don't grow the map.
    pub(crate) fn existing_session(&self, label: &str) -> Option<Arc<VaultSession>> {
        if is_popout(label) {
            return self.popout_session(label);
        }
        self.sessions_guard().get(label).cloned()
    }

    /// The session that currently has vault `vault_id` open, if any.
    pub(crate) fn session_for_vault(&self, vault_id: &str) -> Option<Arc<VaultSession>> {
        self.sessions_guard()
            .values()
            .find(|s| s.active_vault_id().as_deref() == Some(vault_id))
            .cloned()
    }

    /// Every session (snapshot; the map lock is not held by the caller).
    pub(crate) fn all_sessions(&self) -> Vec<Arc<VaultSession>> {
        self.sessions_guard().values().cloned().collect()
    }

    /// Make floating window `floating` share `parent`'s session, bound to the
    /// vault it shows now. A parent that is itself an alias resolves to its
    /// owner, so chains never form.
    pub(crate) fn alias_window(&self, floating: &str, parent: &str) {
        let owner = self.owner_label(parent);
        if owner != floating {
            let token = self.session(parent).session_token();
            self.popouts.add(floating, owner, token);
        }
    }

    /// Drop window `label`. An alias is simply forgotten. An owner's session is
    /// removed (with every alias pointing at it) and returned so the caller
    /// can tear it down.
    pub(crate) fn forget_window(&self, label: &str) -> Option<Arc<VaultSession>> {
        if is_popout(label) {
            self.popouts.remove(label);
            return None;
        }
        let removed = self.sessions_guard().remove(label);
        if removed.is_some() {
            self.popouts.drop_owner(label);
        }
        removed
    }

    /// Labels that should receive events for the session owned by `owner`:
    /// the owner window plus the pop-outs showing the same vault.
    pub(crate) fn window_group(&self, owner: &str) -> Vec<String> {
        let token = self.existing_session(owner).and_then(|s| s.session_token());
        let mut out = vec![owner.to_owned()];
        out.extend(self.popouts.showing(owner, token.as_deref()));
        out
    }
}

/// True when an event listener target belongs to one of `labels`. `Any` and
/// `App` targets are NOT matched: vault events go only to listeners that
/// registered on their own window (see `src/js/core/scoped_events.js`).
fn target_in(target: &EventTarget, labels: &[String]) -> bool {
    match target {
        EventTarget::AnyLabel { label }
        | EventTarget::Window { label }
        | EventTarget::Webview { label }
        | EventTarget::WebviewWindow { label } => labels.iter().any(|l| l == label),
        _ => false,
    }
}

/// Emit `event` only to the windows of the session owned by `owner`. Use for
/// every per-vault event (watcher, index progress, config hot-reload), so a
/// window never sees another vault's file paths or reload triggers.
pub(crate) fn emit_to_session<R: Runtime, S: serde::Serialize + Clone>(
    app: &tauri::AppHandle<R>,
    owner: &str,
    event: &str,
    payload: S,
) -> tauri::Result<()> {
    let labels = match app.try_state::<AppState>() {
        Some(state) => state.window_group(owner),
        None => vec![owner.to_owned()],
    };
    app.emit_filter(event, payload, |t| target_in(t, &labels))
}

/// Emit an event to window `label` alone (it listens with `listenThisWindow`).
pub(crate) fn emit_to_window<R: Runtime, S: serde::Serialize + Clone>(
    app: &tauri::AppHandle<R>,
    label: &str,
    event: &str,
    payload: S,
) -> tauri::Result<()> {
    let labels = [label.to_owned()];
    app.emit_filter(event, payload, |t| target_in(t, &labels))
}

/// Command extractor: the calling window's [`VaultSession`]. Resolved from the
/// webview label Tauri attaches to the IPC message, so JS cannot choose it.
#[derive(Clone)]
pub struct Session(pub(crate) Arc<VaultSession>);

impl Deref for Session {
    type Target = VaultSession;
    fn deref(&self) -> &VaultSession {
        &self.0
    }
}

impl<'de, R: Runtime> CommandArg<'de, R> for Session {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        let webview = command.message.webview_ref();
        let state = webview
            .try_state::<AppState>()
            .ok_or_else(|| InvokeError::from("AppState not managed"))?;
        Ok(Session(state.session(webview.label())))
    }
}

/// [`Session`] for commands only a vault's own window may call: opening,
/// closing or switching the vault, and writing state a pop-out holds just a
/// part of (the layout, bookmarks). From a pop-out they are refused; they
/// would act on the owner's vault behind its back.
#[derive(Clone)]
pub struct OwnerSession(pub(crate) Session);

impl Deref for OwnerSession {
    type Target = Session;
    fn deref(&self) -> &Session {
        &self.0
    }
}

impl<'de, R: Runtime> CommandArg<'de, R> for OwnerSession {
    fn from_command(command: CommandItem<'de, R>) -> Result<Self, InvokeError> {
        if is_popout(command.message.webview_ref().label()) {
            return Err(InvokeError::from("not available in a pop-out window"));
        }
        Session::from_command(command).map(Self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VaultEntry;

    fn open(state: &AppState, label: &str, id: &str) -> Arc<VaultSession> {
        state.config.lock().unwrap().vaults.insert(
            id.to_owned(),
            VaultEntry {
                path: format!("/v/{id}"),
                ts: 0,
                open: true,
                temporary: false,
            },
        );
        let s = state.session(label);
        s.publish_identity(VaultIdentity {
            root: format!("/v/{id}").into(),
            token: format!("tok-{id}"),
            id: id.to_owned(),
            case_insensitive: false,
        });
        s
    }

    #[test]
    fn two_windows_hold_independent_vaults() {
        let state = AppState::default();
        open(&state, "main", "a");
        open(&state, "vault-1", "b");
        let a = state.session("main");
        let b = state.session("vault-1");
        assert_eq!(a.vault_root(), Some(PathBuf::from("/v/a")));
        assert_eq!(b.vault_root(), Some(PathBuf::from("/v/b")));
        assert_eq!(a.session_token().as_deref(), Some("tok-a"));
        assert_eq!(b.session_token().as_deref(), Some("tok-b"));
        assert!(!Arc::ptr_eq(&a.cache, &b.cache));
        assert!(!Arc::ptr_eq(&a.recently_written, &b.recently_written));
        // The registry is shared, not copied.
        assert!(Arc::ptr_eq(&a.config, &b.config));
    }

    #[test]
    fn unknown_window_has_no_vault() {
        let state = AppState::default();
        open(&state, "main", "a");
        assert!(state.session("stranger").vault_root().is_none());
        assert!(state.existing_session("never-seen").is_none());
    }

    #[test]
    fn floating_alias_resolves_to_parent_and_never_chains() {
        let state = AppState::default();
        open(&state, "main", "a");
        state.alias_window("floating-0", "main");
        state.alias_window("floating-1", "floating-0");
        for l in ["floating-0", "floating-1"] {
            assert_eq!(state.owner_label(l), "main");
            assert_eq!(state.session(l).active_vault_id().as_deref(), Some("a"));
        }
        let mut group = state.window_group("main");
        group.sort();
        assert_eq!(group, vec!["floating-0", "floating-1", "main"]);
    }

    #[test]
    fn forgetting_one_window_leaves_the_other() {
        let state = AppState::default();
        open(&state, "main", "a");
        open(&state, "vault-1", "b");
        state.alias_window("floating-0", "vault-1");
        // Dropping an alias does not touch its owner.
        assert!(state.forget_window("floating-0").is_none());
        assert_eq!(
            state.session("vault-1").active_vault_id().as_deref(),
            Some("b")
        );
        // Dropping an owner returns its session and leaves the other intact.
        state.alias_window("floating-1", "vault-1");
        let gone = state.forget_window("vault-1").expect("owner session");
        assert_eq!(gone.active_vault_id().as_deref(), Some("b"));
        assert_eq!(state.owner_label("floating-1"), "floating-1");
        assert_eq!(
            state.session("main").active_vault_id().as_deref(),
            Some("a")
        );
        assert!(state.session_for_vault("b").is_none());
        assert_eq!(state.session_for_vault("a").unwrap().label, "main");
    }

    /// The reproduced overwrite: a pop-out of vault A saved into vault B.
    #[test]
    fn a_popout_never_follows_its_owner_into_another_vault() {
        let state = AppState::default();
        open(&state, "main", "a");
        state.alias_window("floating-0", "main");
        open(&state, "main", "b");
        assert!(state.session("floating-0").vault_root().is_none());
        assert!(state.existing_session("floating-0").is_none());
        assert_eq!(state.window_group("main"), vec!["main"]);
        // Still its owner's to close, and never a session of its own.
        assert_eq!(state.popouts.of_owner("main"), vec!["floating-0"]);
        assert_eq!(state.all_sessions().len(), 1);
        // One opened now shows the new vault.
        state.alias_window("floating-1", "main");
        assert_eq!(
            state.session("floating-1").active_vault_id().as_deref(),
            Some("b")
        );
    }

    #[test]
    fn a_popout_of_a_closed_window_has_no_vault() {
        let state = AppState::default();
        open(&state, "vault-1", "a");
        state.alias_window("floating-0", "vault-1");
        state.forget_window("vault-1");
        assert!(state.session("floating-0").vault_root().is_none());
        assert!(state.all_sessions().is_empty());
    }

    #[test]
    fn session_events_only_match_the_window_group() {
        let labels = vec!["main".to_owned(), "floating-0".to_owned()];
        let wv = |l: &str| EventTarget::WebviewWindow { label: l.into() };
        assert!(target_in(&wv("main"), &labels));
        assert!(target_in(&wv("floating-0"), &labels));
        assert!(!target_in(&wv("vault-1"), &labels));
        assert!(!target_in(&EventTarget::Any, &labels));
        assert!(!target_in(&EventTarget::App, &labels));
    }

    #[test]
    fn active_vault_is_temporary_tracks_the_registry_flag() {
        let state = AppState::default();
        let s = state.session("main");
        assert!(!s.active_vault_is_temporary(), "no vault open");
        open(&state, "main", "real");
        assert!(!s.active_vault_is_temporary());
        state
            .config
            .lock()
            .unwrap()
            .vaults
            .get_mut("real")
            .unwrap()
            .temporary = true;
        assert!(s.active_vault_is_temporary());
        s.clear_identity();
        assert!(!s.active_vault_is_temporary());
    }

    /// A plugin program, worker token or file handle belongs to the vault it
    /// was started in: none may outlive the vault in this window.
    #[test]
    fn leaving_a_vault_drops_the_plugin_runtime() {
        let state = AppState::default();
        let s = open(&state, "main", "a");
        let exec = s.plugin_exec();
        let net = s.plugin_net();
        let token = s.plugin_tokens().mint("p", Default::default());
        s.clear_identity();
        assert!(!Arc::ptr_eq(&exec, &s.plugin_exec()), "programs kept");
        assert!(!Arc::ptr_eq(&net, &s.plugin_net()), "connections kept");
        assert!(s.plugin_tokens().get(&token).is_none(), "token kept");
    }
}
