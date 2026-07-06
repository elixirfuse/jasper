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
    state.workspace = deserializeWorkspace(doc);
    renderWorkspaceTree();
  });
}

async function _handleCliOpenVault(vaultId) {
  if (typeof vaultId !== 'string') return;
  try {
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

function _handleCliOpenFile(payload) {
  const { rel_path } = payload || {};
  if (!rel_path) return;
  const name = rel_path.split('/').pop().replace(/\.md$/, '');
  openFileInEditor(name, rel_path);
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

// Subscribe to `cli://...` events.
function registerCliListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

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

// Flush every pending debounced write before the window closes.
async function _flushAllPendingSaves() {
  try {
    await Promise.all([
      flushEditorSavesNow(),
      flushHotkeysNow(),
      flushWorkspaceNow(),
      flushVaultConfigNow(),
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
