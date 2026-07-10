/* ═══════════════════════════════════════════════════════
   JASPER UI — listeners.js
   Tauri, watcher, and CLI event listener registration.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _cliVaultSwitchInFlight = null;

// Subscribe to `vault://changed` events emitted by the Rust watcher.
function registerWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://changed', async (event) => {
    const { rel_path } = event.payload || {};

    if (rel_path && state && state.workspace) {
      const dirtyTab = getAllLeafIds(state.workspace.root)
        .map(id => findNodeById(state.workspace.root, id))
        .flatMap(leaf => leaf.tabs)
        .find(t => t.path === rel_path && t.dirty);
      if (dirtyTab) {
        const label = dirtyTab.title || rel_path;
        showToast(`"${label}" was changed externally. Save or discard your edits to sync.`);
      }
    }

    await reloadVaultTree();
  });
}

// Re-read the vault tree from the backend and rebuild VAULT, preserving open folders.
async function reloadVaultTree() {
  const openFolders = new Set(
    VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path)
  );

  try {
    const nodes = await api.readVaultTree();
    VAULT = nodes.map(n => toVaultNode(n, openFolders));
  } catch (err) {
    if (err.code !== 'NoVault') {
      console.error('[watcher] readVaultTree failed after change event:', err);
    }
    return;
  }

  renderFileTree();
}

// Subscribe to `vault://config-changed` events.
function registerConfigWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://config-changed', (event) => {
    const cfg = (event && event.payload && event.payload.config) || null;
    if (!cfg) return;
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);
    if (state.settingsOpen) {
      _applySettingsToPanel();
    }
  });
}

// Subscribe to `vault://hotkeys-changed` events.
function registerHotkeysWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://hotkeys-changed', (event) => {
    const hk = (event && event.payload && event.payload.hotkeys) || null;
    if (!hk) return;
    mergeHotkeys(hk);
    if (state.settingsOpen && state.activeSettingsTab === 'hotkeys') {
      renderHotkeysPanel();
    }
  });
}

// Subscribe to `vault://workspace-changed` events.
function registerWorkspaceWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  eventApi.listen('vault://workspace-changed', (event) => {
    const doc = (event && event.payload && event.payload.workspace) || null;
    if (!doc) return;
    // Floating windows are per-device session state, not synced layout: this
    // window's live children (spawned at boot or via popOutLeaf) must survive a
    // hot-reload of workspace.json from another device. Keep the live list;
    // never adopt the disk doc's floatingWindows (would orphan live windows and
    // clone another machine's layout onto this one).
    const localFloating = state.workspace.floatingWindows;
    state.workspace = deserializeWorkspace(doc);
    state.workspace.floatingWindows = localFloating;
    renderWorkspaceTree();
  });
}

async function _handleCliOpenVault(vaultId) {
  if (typeof vaultId !== 'string') return;
  try {
    flushHotkeysNow();
    flushWorkspaceNow();
    flushVaultConfigNow();
    // Tear down the OLD vault's plugins before switching context so a pending
    // onload/onunload doesn't run against the new vault's App state. Mirrors
    // the cold-start ordering (open -> config -> boot) in reverse on the way
    // out. _shutdownPlugins is internally guarded and a no-op when nothing is
    // loaded, but wrap it so a plugin unload throwing can't abort the switch.
    try { await _shutdownPlugins(); } catch (e) { console.warn('[cli] shutdown plugins failed:', e); }
    const nodes = await api.openVault(vaultId);
    VAULT = nodes.map(n => toVaultNode(n, null));
    await _loadAndApplyVaultConfig();
    // Boot the NEW vault's plugins after the vault is open and per-vault config
    // is loaded (same ordering as the cold-start reopen in main.js). Failure
    // here is non-fatal: _bootPlugins is internally try/catch-guarded, this is
    // belt-and-suspenders so a plugin load error never surfaces as an
    // "open vault failed" toast.
    try { await _bootPlugins(); } catch (e) { console.warn('[cli] boot plugins failed:', e); }
    renderFileTree();
    renderTabs();
  } catch (err) {
    showToast(`CLI: open vault failed: ${err.message || err.code || err}`);
  }
}

function _handleCliOpenFile(payload) {
  const { rel_path } = payload || {};
  if (!rel_path) return;
  openFileInEditor(displayName(rel_path), rel_path);
}

function _handleCliSearch(payload) {
  const { query } = payload || {};
  setLeftPanel(true);
  state.activePanel = 'search';
  $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
  const searchBtn = document.querySelector('.header-icon[data-panel="search"]');
  if (searchBtn) searchBtn.classList.add('active');
  $$('#left-panel .panel-view').forEach(v => v.classList.remove('active'));
  const searchPanel = $('panel-search');
  if (searchPanel) searchPanel.classList.add('active');
  const input = $('panel-search-input');
  if (input) {
    input.value = query || '';
    input.dispatchEvent(new Event('input', { bubbles: true }));
  }
}

function _handleCliCommand(payload) {
  const { id } = payload || {};
  if (id) handleAction(id, null);
}

// cli:// verb routing — ONE dispatch table shared by the live listener and the
// cold-start replay, so both route identically AND both get the vault-switch
// in-flight gating (the replay path previously open-coded the chain without it).
const _CLI_HANDLERS = {
  'cli://open-file': (p) => _handleCliOpenFile(p || {}),
  'cli://search':    (p) => _handleCliSearch(p || {}),
  'cli://command':   (p) => _handleCliCommand(p || {}),
};

// open-vault is special: it publishes the vault-switch promise the other verbs
// await first, so an open-file arriving mid-switch lands in the new vault.
async function _dispatchCliEvent(name, payload) {
  if (name === 'cli://open-vault') {
    _cliVaultSwitchInFlight = _handleCliOpenVault(payload);
    await _cliVaultSwitchInFlight;
    _cliVaultSwitchInFlight = null;
    return;
  }
  const handler = _CLI_HANDLERS[name];
  if (!handler) return;
  if (_cliVaultSwitchInFlight) await _cliVaultSwitchInFlight;
  handler(payload);
}

// Subscribe to `cli://...` events.
function registerCliListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  for (const name of ['cli://open-vault', ...Object.keys(_CLI_HANDLERS)]) {
    eventApi.listen(name, (event) => _dispatchCliEvent(name, event && event.payload));
  }
}

// Replay any pending CLI events resolved from cold-start argv.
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
    await _dispatchCliEvent(name, parsed);
  }
}

// Flush every pending debounced write before the window closes.
async function _flushAllPendingSaves() {
  try {
    await Promise.all([
      flushEditorSavesNow(),
      flushHotkeysNow(),
      flushWorkspaceNow(),
      flushVaultConfigNow(),
      _shutdownPlugins(),
    ]);
  } catch (err) {
    console.warn('[quit] flush failed:', err);
  }
}

// Wire the appWindow onCloseRequested handler.
function registerCloseFlush() {
  const winApi = window.__TAURI__ && window.__TAURI__.window;
  if (!winApi || typeof winApi.getCurrentWindow !== 'function') {
    window.addEventListener('beforeunload', () => { _flushAllPendingSaves(); });
    return;
  }
  const appWindow = winApi.getCurrentWindow();
  let closing = false;
  appWindow.onCloseRequested(async (event) => {
    if (closing) return;
    event.preventDefault();
    closing = true;
    await _flushAllPendingSaves();
    await appWindow.destroy();
  }).catch(err => console.warn('[quit] onCloseRequested wiring failed:', err));
}
