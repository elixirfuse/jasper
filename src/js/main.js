/* ═══════════════════════════════════════════════════════
   JASPER UI — main.js
   Entry point. Wires the initial render once the DOM is ready.
   Loaded last so every function above is already defined.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Vault-change listener ────────────────────────────────
// Subscribe to `vault://changed` events emitted by the Rust watcher.
// On each event:
//  1. If the changed path is open in a dirty tab, signal a conflict instead
//     of silently clobbering unsaved edits.
//  2. Re-fetch the tree from the backend, preserve open/closed folder state,
//     and re-render.
// Safe to call before or after any vault is selected; if no vault is open,
// readVaultTree() will throw NoVault and we bail silently.
function registerWatcherListener() {
  // Guard: __TAURI__ may not be available outside the Tauri runtime
  // (e.g. during headless Playwright tests the mock is injected instead).
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://changed', async (event) => {
    const { kind, rel_path } = event.payload || {};

    // Conflict detection: if the changed file is open in a dirty tab, warn the
    // user instead of silently overwriting their unsaved edits.
    if (rel_path && state && state.workspace) {
      const dirtyTab = getAllLeafIds(state.workspace.root)
        .map(id => findNodeById(state.workspace.root, id))
        .flatMap(leaf => leaf.tabs)
        .find(t => t.path === rel_path && t.dirty);
      if (dirtyTab) {
        const label = dirtyTab.title || rel_path;
        showToast(`"${label}" was changed externally. Save or discard your edits to sync.`);
        // Do NOT refresh the tree entry or reload the file; the user must
        // explicitly save/discard. Still refresh the tree structure (folders,
        // other files) below.
      }
    }

    // Capture open-folder state before overwriting VAULT.
    const openFolders = new Set(
      VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path)
    );

    try {
      const nodes = await api.readVaultTree();
      VAULT = nodes.map(n => ({
        type:     n.kind,
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? openFolders.has(n.rel_path) : undefined,
      }));
    } catch (err) {
      if (err.code !== 'NoVault') {
        console.error('[watcher] readVaultTree failed after change event:', err);
      }
      return;
    }

    renderFileTree();
  });
}

// ── Per-vault config-change listener (EH-0015 §2 hot-reload) ──
// Subscribe to `vault://config-changed` events emitted by the Rust watcher
// when `.jasper/{app,appearance,hotkeys}.json` change on disk. The payload
// carries the re-merged config; we update state.vaultConfig, re-apply the
// appearance CSS vars, and refresh the settings panel so a live external edit
// (or another tool) is reflected without a restart. Safe before/after any vault
// is open — if none is open the event simply isn't emitted.
function registerConfigWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://config-changed', (event) => {
    const cfg = (event && event.payload && event.payload.config) || null;
    if (!cfg) return;
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);          // re-apply --accent / --font-size
    if (state.settingsOpen) {
      _applySettingsToPanel();        // refresh the visible panel controls
    }
  });
}

// ── Per-vault hotkeys-change listener (EH-0016 hot-reload) ──
// Subscribe to `vault://hotkeys-changed` events emitted by the Rust watcher
// when `.jasper/hotkeys.json` changes on disk (e.g. external edit, or another
// tool). The payload carries the re-merged hotkey map; we swap it into the live
// registry and refresh the Hotkeys settings panel if it's open. Safe before/after
// any vault is open.
function registerHotkeysWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://hotkeys-changed', (event) => {
    const hk = (event && event.payload && event.payload.hotkeys) || null;
    if (!hk) return;
    // mergeHotkeys expects a { commandId: [chord,...] } map; the Rust side
    // serializes HotkeyMap to that exact shape.
    mergeHotkeys(hk);
    if (state.settingsOpen && state.activeSettingsTab === 'hotkeys') {
      renderHotkeysPanel();
    }
  });
}

// ── Per-vault workspace-change listener (EH-0013 hot-reload) ──
// Subscribe to `vault://workspace-changed` events emitted by the Rust watcher
// when `.jasper/workspace.json` changes on disk (e.g. external edit). Swaps
// the freshly loaded split-tree into state.workspace and rebuilds the DOM.
// A full renderWorkspaceTree() tears down every live CM6 instance, so an
// external edit landing mid-drag would visibly interrupt a resize — an
// acceptable, rare edge case, not worth a cross-file "is dragging" guard for.
function registerWorkspaceWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://workspace-changed', (event) => {
    const doc = (event && event.payload && event.payload.workspace) || null;
    if (!doc) return;
    state.workspace = deserializeWorkspace(doc);
    renderWorkspaceTree();
  });
}

// ── CLI dispatch listener (EH-0006) ──────────────────────
// Subscribe to `cli://...` events emitted by the single-instance callback /
// socket daemon. These arrive when a CLI invocation (`jasper file=…`,
// `jasper search="…"`) targets this running instance. Each handler mirrors the
// user-facing flow: open-vault switches the active vault, open-file opens an
// editor tab, search opens the search panel seeded with the query, command
// dispatches a registered command id. Safe before/after any vault is open.
//
// open-vault is async (it awaits a full vault-open round trip); the other
// three are synchronous verbs that can arrive in the SAME CLI invocation
// (`jasper vault=Other file=Note.md` emits open-vault then open-file back to
// back). `_cliVaultSwitchInFlight` tracks the in-progress switch so the verb
// handlers wait for it instead of racing it and acting against the still-old
// vault's frontend state.
let _cliVaultSwitchInFlight = null;

async function _handleCliOpenVault(vaultId) {
  if (typeof vaultId !== 'string') return;
  try {
    // Flush any pending debounced saves against the OUTGOING vault before
    // switching — once api.openVault() resolves, the backend's
    // vault_root/active_hotkeys/active_workspace/active_vault_config already
    // point at the new vault, so a save that fires afterward would silently
    // miss (or misdirect) the pending change.
    flushHotkeysNow();
    flushWorkspaceNow();
    flushVaultConfigNow();
    const nodes = await api.openVault(vaultId);
    VAULT = nodes.map(n => ({
      type:     n.kind,
      name:     n.name,
      rel_path: n.rel_path,
      depth:    n.depth,
      open:     n.kind === 'folder' ? false : undefined,
    }));
    await _loadAndApplyVaultConfig();
    renderFileTree();
    renderTabs();
  } catch (err) {
    showToast(`CLI: open vault failed: ${err.message || err.code || err}`);
  }
}

// Open a file in the editor. Payload: { vault_id, rel_path }.
function _handleCliOpenFile(payload) {
  const { rel_path } = payload || {};
  if (!rel_path) return;
  const name = rel_path.split('/').pop().replace(/\.md$/, '');
  openFileInEditor(name, rel_path);
}

// Open the search panel seeded with a query. Payload: { vault_id, query }.
function _handleCliSearch(payload) {
  const { query } = payload || {};
  setLeftPanel(true);
  state.activePanel = 'search';
  $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
  const searchBtn = document.querySelector('.header-icon[data-panel="search"]');
  if (searchBtn) searchBtn.classList.add('active');
  // Scope to #left-panel — bare .panel-view would also strip #panel-backlinks's
  // .active (EH-0013 §6 right-sidedock), blanking the right dock on every
  // `jasper search=` CLI dispatch. Matches the toggle-panel fix in actions.js.
  $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
  const searchPanel = $('panel-search');
  if (searchPanel) searchPanel.classList.add('active');
  const input = $('panel-search-input');
  if (input) {
    input.value = query || '';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }
}

// Dispatch a registered command id. Payload: { vault_id, id }.
function _handleCliCommand(payload) {
  const { id } = payload || {};
  if (id) handleAction(id, null);
}

function registerCliListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  // Open a different vault (emitted before open-file/search/command when the
  // CLI target isn't the currently-active one). Reuses the startup open flow.
  eventApi.listen('cli://open-vault', async (event) => {
    _cliVaultSwitchInFlight = _handleCliOpenVault(event && event.payload);
    await _cliVaultSwitchInFlight;
    _cliVaultSwitchInFlight = null;
  });

  eventApi.listen('cli://open-file', async (event) => {
    if (_cliVaultSwitchInFlight) await _cliVaultSwitchInFlight;
    _handleCliOpenFile((event && event.payload) || {});
  });

  eventApi.listen('cli://search', async (event) => {
    if (_cliVaultSwitchInFlight) await _cliVaultSwitchInFlight;
    _handleCliSearch((event && event.payload) || {});
  });

  eventApi.listen('cli://command', async (event) => {
    if (_cliVaultSwitchInFlight) await _cliVaultSwitchInFlight;
    _handleCliCommand((event && event.payload) || {});
  });
}

// Replay any CLI request that was resolved from this process's own cold-start
// argv (see `dispatch_own_argv_on_cold_start` in lib.rs) before this
// instance's own `cli://...` listeners existed to receive it as a live
// event. Pull-based specifically to avoid that race: call once, early in
// startup, after registerCliListener() so an OS single-instance re-launch
// arriving in this same window still finds a listener. No-op outside the
// Tauri runtime or when nothing is pending.
async function _replayPendingCliEvents() {
  if (!window.__TAURI__) return;
  let events;
  try {
    events = await api.takePendingCliEvents();
  } catch (err) {
    return;
  }
  for (const [name, payload] of events || []) {
    let parsed;
    try { parsed = JSON.parse(payload); } catch (_) { parsed = payload; }
    if (name === 'cli://open-vault') {
      _cliVaultSwitchInFlight = _handleCliOpenVault(parsed);
      await _cliVaultSwitchInFlight;
      _cliVaultSwitchInFlight = null;
    } else if (name === 'cli://open-file') {
      _handleCliOpenFile(parsed || {});
    } else if (name === 'cli://search') {
      _handleCliSearch(parsed || {});
    } else if (name === 'cli://command') {
      _handleCliCommand(parsed || {});
    }
  }
}

document.addEventListener('DOMContentLoaded', async () => {
  // ── Seed the hotkey registry (EH-0016) ─────────────────
  // Initialise state.hotkeys from DEFAULT_HOTKEYS before any keydown fires
  // (and before the auto-open below), so global bindings work even on the
  // no-vault screen. This MUST run before _loadAndApplyVaultConfig() (called
  // from the auto-open path just below), not after: loadHotkeys() ->
  // mergeHotkeys() correctly merges a vault's persisted overrides on top of
  // these defaults, but initHotkeys() unconditionally re-seeds every default
  // command — calling it afterwards would silently clobber the merge back to
  // factory defaults on every single-vault auto-open.
  initHotkeys();

  // ── Auto-open a registered vault if exactly one exists (EH-0009) ──
  // On startup the backend reconciles and prunes jasper.json. If a single vault
  // is registered we open it directly (basic convenience; multi-vault UI is a
  // later card). Errors here are non-fatal — we fall through to the readVaultTree
  // path which shows the "Open vault" placeholder when no vault is open.
  try {
    const vaults = await api.listVaults();
    if (vaults && vaults.length === 1) {
      const nodes = await api.openVault(vaults[0].id);
      VAULT = nodes.map(n => ({
        type:     n.kind,
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? false : undefined,
      }));
      // Load the per-vault config (EH-0015 §2) and apply appearance immediately
      // so the first paint of an auto-opened vault uses its accent/font.
      await _loadAndApplyVaultConfig();
    }
  } catch (err) {
    // NoVault/NotFound/NotFound are benign on first launch; log others quietly.
    if (err && err.code !== 'NoVault' && err.code !== 'NotFound') {
      console.warn('[startup] auto-open registered vault failed:', err);
    }
  }

  // Load the real vault tree from the backend before rendering (only if the
  // auto-open above didn't already populate VAULT).
  // api.readVaultTree() returns Vec<FileNode> with shape { kind, name, rel_path, depth }.
  // We normalise to the frontend VAULT shape ({ type, name, rel_path, depth, open }).
  // On NoVault the catch block leaves VAULT empty; renderFileTree() shows the placeholder.
  if (VAULT.length === 0) {
    try {
      const nodes = await api.readVaultTree();
      VAULT = nodes.map(n => ({
        type:     n.kind,          // 'file' | 'folder' (Rust field is `kind`)
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? false : undefined,
      }));
    } catch (err) {
      // NoVault is expected on first launch; other errors are surfaced as a toast.
      if (err.code !== 'NoVault') {
        console.error('readVaultTree failed:', err);
      }
      // VAULT stays [] — renderFileTree will show the "Open vault" placeholder.
    }
  }

  // Build the workspace split-tree DOM (EH-0013) before renderTabs()/
  // bindEvents() look up #tab-bar — those elements now live inside the
  // per-leaf template this clones, not statically in index.html.
  renderWorkspaceTree();
  renderFileTree();
  renderTabs();
  bindEvents();
  updateWordCount();

  // ── Restore Vim keymap setting (EH-0010) ───────────────
  // Read the persisted toggle before any editor mounts so the first edit tab
  // starts in the right mode.
  try {
    if (localStorage.getItem('jasper.vim') === '1') {
      state.vimMode = true;
    }
  } catch (_) { /* localStorage may be unavailable in some contexts */ }

  // ── Load and apply persisted settings (EH-0009) ────────
  // Global settings (vault_path, insider, …). Appearance now lives per-vault
  // (EH-0015 §2): if a vault was auto-opened above, state.vaultConfig was
  // already applied; otherwise the no-vault state keeps the stylesheet defaults.
  try {
    const s = await api.getSettings();
    state.settings = s;
  } catch (err) {
    // Outside Tauri runtime (Playwright headless, dev browser) or first-run:
    // leave the stylesheet defaults in place.
    console.warn('[settings] getSettings failed, using defaults:', err);
  }

  // ── Warm the resource-prefix cache (§3 frontend URL translation) ────
  // Pre-fetch the jasper-vault:// session token so the first reading-view
  // render doesn't pay a round-trip when rewriting media embed srcs. Failure
  // is non-fatal: api.getResourceUrl() returns the vault-relative path
  // unchanged when no prefix is cached, so embeds degrade to a broken-image
  // icon rather than crashing — and a later getResourcePrefix() call can
  // still populate the cache. Outside the Tauri runtime this just throws and
  // is swallowed, matching how getSettings above degrades.
  try {
    await api.getResourcePrefix();
  } catch (err) {
    if (err && err.code !== 'NoVault') {
      console.warn('[startup] getResourcePrefix warm-up failed:', err);
    }
  }

  renderSettingsPanel(state.activeSettingsTab);

  // Register the filesystem-watcher event listeners after initial render.
  registerWatcherListener();
  registerConfigWatcherListener();
  registerHotkeysWatcherListener();
  registerWorkspaceWatcherListener();
  registerCliListener();
  await _replayPendingCliEvents();
});
