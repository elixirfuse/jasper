/* ═══════════════════════════════════════════════════════
   JASPER UI — listeners.js
   Tauri, watcher, and CLI event listener registration.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _cliVaultSwitchInFlight = null;

// Subscribe to `vault://changed-batch`: the Rust watcher emits ONE event per
// debounced batch, payload `[{kind, rel_path}, ...]`. Per-path work (tab
// refresh / conflict toast) runs for each entry; the full tree reload and the
// sidebar refresh run ONCE per batch (a 500-file checkout is one reload, not 500).
function registerWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  listenThisWindow('vault://changed-batch', async (event) => {
    const changes = Array.isArray(event && event.payload) ? event.payload : [];
    if (changes.length === 0) return;

    _applyWatcherBatchToTabs(changes);

    // The plugin file list before this batch, to tell a 'renamed' path that
    // appeared from one that was rewritten (see _resolveRenamedChanges).
    const knownBefore = new Set((window.__pluginApp && window.__pluginApp._fileList) || []);
    await reloadVaultTree();
    if (typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
    const resolved = window.__pluginApp ? await _resolveRenamedChanges(changes, knownBefore) : [];

    // Plugin API contract (docs/PLUGIN.md): refresh metadataCache mirror for
    // modified/created/removed files, then fire app.vault events.
    if (window.__pluginApp?.metadataCache && typeof api.getFileCachedMetadata === 'function') {
      const mc = window.__pluginApp.metadataCache;
      const seenPaths = new Set();
      for (const change of resolved) {
        if (seenPaths.has(change.rel_path)) continue;
        seenPaths.add(change.rel_path);
        if (change.kind === 'removed') {
          mc._removeFile(change.rel_path);
        } else if (change.rel_path.endsWith('.md') || change.rel_path.endsWith('.canvas')) {
          try {
            const upd = await api.getFileCachedMetadata(change.rel_path);
            mc._updateFileFromDto(change.rel_path, upd);
          } catch (_) {}
        }
      }
    }

    if (window.__pluginApp?.vault) {
      const kindMap = { created: 'create', modified: 'modify', removed: 'delete' };
      for (const change of resolved) {
        const evName = kindMap[change.kind];
        if (evName) {
          // The held instance (files.js _heldFile), so a plugin that stored
          // the TFile finds the same object; a removed path gets its last one.
          window.__pluginApp.vault.trigger(evName, _heldFile(window.__pluginApp.vault, change.rel_path));
        }
      }
    }
  });
}

function _applyWatcherBatchToTabs(changes) {
  for (const change of changes) {
    if (!change) continue;
    if (change.kind === 'other') {
      // The watcher lost events below this folder ('' = the vault). Nothing
      // says a given note changed, so only tabs without unsaved text re-read.
      const under = change.rel_path ? change.rel_path + '/' : '';
      for (const { leaf, t } of _openTextTabs()) {
        if (t.path.startsWith(under) && !t.dirty) _refreshCleanTabFromDisk(leaf, t);
      }
    }
    _applyWatcherChangeToTabs(change.rel_path);
  }
}

// What every window needs, pop-outs included: open tabs follow writes and
// renames the app itself made (another window, the CLI, a link rewrite).
// Without it a tab keeps the old text and the next keystroke saves it back.
function registerOwnWriteListeners() {
  if (!(window.__TAURI__ && window.__TAURI__.event)) return;
  listenThisWindow('vault://own-changes', (event) => {
    const paths = new Set(Array.isArray(event && event.payload) ? event.payload : []);
    if (!paths.size || !state || !state.workspace) return;
    for (const { leaf, t } of _openTextTabs()) {
      // A dirty tab holds newer typing than the write this reports.
      if (paths.has(t.path) && !t.dirty) _refreshCleanTabFromDisk(leaf, t);
    }
    // A note a pop-out created (a followed link, a pasted image).
    if (_showsPopoutChanges()
        && [...paths].some(p => !/(^|\/)\./.test(p) && !VAULT.some(n => n.rel_path === p))) reloadVaultTree();
  });
  listenThisWindow('vault://entry-renamed', (event) => {
    const { from, to } = (event && event.payload) || {};
    if (!from || !to || from === to) return;
    const moved = _openTabsUnder(from);
    _remapOpenTabsForRename(from, to);
    window.__pluginApp?.vault?._noteRenamed?.(from, to);
    // Text typed before the news arrived could not be saved to the old path.
    for (const { leaf, t } of moved) if (t.dirty) saveActiveTab(t.id, leaf.id);
    if (_showsPopoutChanges()) reloadVaultTree();
  });
}

// The file tree follows what this window does itself; a pop-out has no tree.
function _showsPopoutChanges() {
  return !!state.sharesVault && !state.isFloatingWindow;
}

// Pop-outs have no file tree, so they skip registerWatcherListener; their tabs
// still have to follow outside changes.
function registerTabOnlyWatcherListener() {
  if (!(window.__TAURI__ && window.__TAURI__.event)) return;
  listenThisWindow('vault://changed-batch', (event) => {
    const changes = Array.isArray(event && event.payload) ? event.payload : [];
    _applyWatcherBatchToTabs(changes);
  });
}

// A watcher 'renamed' entry names ONE path and never the old one: notify
// reports each side of a rename on its own, and on macOS an atomic save is a
// rename of a dot-prefixed temp file (filtered out) over the note. Obsidian's
// vault 'rename' passes (file, oldPath), and plugin handlers read it (Kanban,
// Excalidraw and Templater call oldPath.startsWith), so 'rename' is never
// fired from here. Each 'renamed' path becomes what the disk says now:
// present and known before = 'modified', present and new = 'created', gone
// and known before = 'removed', gone and never known = nothing. Other kinds
// pass through. A stat failure other than "not found" drops the entry.
async function _resolveRenamedChanges(changes, knownBefore) {
  const out = [];
  for (const change of changes) {
    if (!change || !change.rel_path) continue;
    if (change.kind !== 'renamed') {
      out.push(change);
      continue;
    }
    const p = change.rel_path;
    const known = knownBefore.has(p) || knownBefore.has(p + '/');
    let present;
    try {
      await api.getFileStat(p);
      present = true;
    } catch (err) {
      const missing = err && (err.code === 'NotFound'
        || (err.code === 'Io' && /no such file or directory|os error 2\b/i.test(String(err.message || ''))));
      if (!missing) continue;
      present = false;
    }
    if (present) out.push({ kind: known ? 'modified' : 'created', rel_path: p });
    else if (known) out.push({ kind: 'removed', rel_path: p });
  }
  return out;
}

// Subscribe to `vault://plugin-data-changed`: notify the loaded plugin's
// onExternalSettingsChange() when its data.json changes on disk (e.g. via sync).
function registerPluginDataWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  listenThisWindow('vault://plugin-data-changed', async (event) => {
    const pluginId = event?.payload?.plugin_id;
    if (!pluginId) return;
    const plugin = window._getLoadedPlugin?.(pluginId);
    if (!plugin) return;
    try {
      await plugin.onExternalSettingsChange?.();
    } catch (err) {
      console.warn(`[plugins] ${pluginId}.onExternalSettingsChange() threw`, err);
    }
    if (state.settingsOpen && state.activeSettingsTab === `plugin:${pluginId}` && plugin.settingTab) {
      try { plugin.settingTab._show ? plugin.settingTab._show() : plugin.settingTab.display(); } catch (_) {}
    }
  });
}

// Per-path half of a watcher change: ask about a dirty tab on the path,
// re-read every clean tab on it.
function _applyWatcherChangeToTabs(rel_path) {
  if (!rel_path || !state || !state.workspace) return;
  const matching = getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .flatMap(leaf => (leaf.tabs || []).map(t => ({ leaf, t })))
    .filter(({ t }) => t.path === rel_path);
  // Two versions now: hold the tab's saves and let the user pick one.
  const dirty = matching.filter(({ t }) => t.dirty).map(({ t }) => t);
  if (dirty.length && typeof noteExternalChange === 'function') noteExternalChange(rel_path, dirty);
  // Refresh every CLEAN open tab pointing at the changed file: its cached
  // tab.content / reading-view HTML are now stale relative to disk. The md
  // view mounts straight from tab.content (no re-read), so we must re-read
  // here rather than null it out. Dirty tabs are handled above.
  for (const { leaf, t } of matching) {
    if (!t.dirty) _refreshCleanTabFromDisk(leaf, t);
  }
}

function _bumpTabVersion(tab) {
  if (tab) tab._version = (tab._version || 0) + 1;
}

// Re-read a clean open tab's content from disk after an external change and,
// if it's the visible active tab, re-render it. Async read is re-validated on
// resolve (the user may have edited/closed/switched/saved the tab meanwhile).
function _refreshCleanTabFromDisk(leaf, tab) {
  if (!tab.path) return Promise.resolve();
  const startVer = tab._version || 0;
  return api.readFile(tab.path).then(text => {
    const live = (leaf.tabs || []).find(x => x.id === tab.id);
    if (!live || live.path !== tab.path) return;
    if (live.dirty) {
      // Typing began during the read, on top of the old text.
      if (typeof noteExternalChange === 'function') noteExternalChange(live.path, [live]);
      return;
    }
    if ((live._version || 0) !== startVer) return;
    if (live.content === text) return; // unchanged (e.g. our own echoed write)
    live.content = text;
    _bumpTabVersion(live);
    live._renderedHtml = null;
    if (window._loadIntoPluginView?.(leaf.id, live)) return;
    if (leaf.activeTabId === live.id && typeof renderEditorForActiveTab === 'function') {
      renderEditorForActiveTab(leaf.id);
    }
  }).catch(() => { /* deleted/unreadable — reloadVaultTree drops it from the tree */ });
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

  // Keep the plugin App's file view in sync with the tree. Without this,
  // app._fileList retains its boot-time snapshot and vault.getMarkdownFiles()
  // etc. drift the moment the watcher fires. Folders carry a trailing '/'
  // marker (see _vaultPluginFileList).
  if (window.__pluginApp && typeof _vaultPluginFileList === 'function') {
    window.__pluginApp._fileList = _vaultPluginFileList();
  }
}

// Subscribe to `vault://config-changed` events.
function registerConfigWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  listenThisWindow('vault://config-changed', (event) => {
    const cfg = (event && event.payload && event.payload.config) || null;
    if (!cfg) return;
    const prevEditMode = state.vaultConfig && state.vaultConfig.default_edit_mode;
    const prevProps = state.vaultConfig && state.vaultConfig.properties_display;
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);
    if (cfg.default_edit_mode !== prevEditMode && typeof reapplyDefaultEditMode === 'function') {
      reapplyDefaultEditMode();
    }
    if (typeof applyEditorPrefs === 'function') applyEditorPrefs();
    if (cfg.properties_display !== prevProps && typeof renderAllPropertiesPanels === 'function') {
      renderAllPropertiesPanels();
    }
    if (state.settingsOpen) {
      _applySettingsToPanel();
    }
  });
}

// Subscribe to `app://settings-changed` (global settings saved by any window).
function registerSettingsChangedListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  eventApi.listen('app://settings-changed', (event) => {
    _applyGlobalSettingsChange(event && event.payload);
  });
}

// Subscribe to `vault://themes-changed` events (community theme add/edit/remove
// under .jasper/themes/). Refresh the Themes control if the Appearance panel is
// open, and re-apply so an edit to the active community theme's CSS hot-reloads.
function registerThemesWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  listenThisWindow('vault://themes-changed', () => {
    if (typeof _initThemesControl === 'function'
        && state.settingsOpen && state.activeSettingsTab === 'appearance') {
      _initThemesControl();
    }
    // applyTheme re-scans the community list and re-injects when the active
    // css_theme is a community theme; a cheap no-op for built-ins.
    if (typeof applyTheme === 'function') applyTheme();
  });
}

// Subscribe to `vault://hotkeys-changed` events.
function registerHotkeysWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  listenThisWindow('vault://hotkeys-changed', (event) => {
    const hk = (event && event.payload && event.payload.hotkeys) || null;
    if (!hk) return;
    _applyHotkeysReload(hk);
    if (state.settingsOpen && state.activeSettingsTab === 'hotkeys') {
      renderHotkeysPanel();
    }
  });
}

// Subscribe to `vault://workspace-changed` events.
function registerWorkspaceWatcherListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;

  listenThisWindow('vault://workspace-changed', (event) => {
    const doc = (event && event.payload && event.payload.workspace) || null;
    if (!doc) return;
    _applyWorkspaceReload(doc).catch(err => console.warn('[workspace] reload failed:', err));
  });
}

function _anyTabDirty(node) {
  if (!node) return false;
  if (node.tabs && node.tabs.some(t => t.dirty)) return true;
  return !!(node.children && node.children.some(_anyTabDirty));
}

// Adopt a workspace.json changed outside this window (another synced device).
// deserializeWorkspace yields content-less clean tabs, so swapping it in with
// edits still pending would drop that text. Write pending edits first; if any
// tab is still dirty (a save failed, or typing went on meanwhile) keep the
// local layout: the next local layout save then wins, which loses a layout
// change from the other device, never text. Resolves whether it adopted.
async function _applyWorkspaceReload(doc) {
  try {
    await Promise.all([
      typeof flushEditorSavesNow === 'function' ? flushEditorSavesNow() : null,
      typeof flushAllCanvasSavesNow === 'function' ? flushAllCanvasSavesNow() : null,
    ]);
  } catch (err) {
    console.warn('[workspace] flush before reload failed:', err);
  }
  if (_anyTabDirty(state.workspace && state.workspace.root)) return false;
  // Floating windows are per-device session state, not synced layout: this
  // window's live children (spawned at boot or via popOutTab) must survive a
  // hot-reload of workspace.json from another device. Keep the live list;
  // never adopt the disk doc's floatingWindows (would orphan live windows and
  // clone another machine's layout onto this one).
  const localFloating = state.workspace.floatingWindows;
  if (typeof _disposeAllLeafViews === 'function') _disposeAllLeafViews();
  state.workspace = deserializeWorkspace(doc);
  state.workspace.floatingWindows = localFloating;
  renderWorkspaceTree();
  return true;
}

async function _handleCliOpenVault(vaultId) {
  if (typeof vaultId !== 'string') return;
  try {
    // Flush ALL pending debounced writes (editor + canvas + the three config
    // debounces) against the OLD vault before switching — the previous
    // hotkeys/workspace-only flush left editor/canvas edits to misdirect onto
    // the new vault (or get dropped). Shared with the UI switch path.
    // _prepareVaultSwitch (file_tree.js) also tears down the OLD vault's
    // plugins before switching context so a pending onload/onunload doesn't
    // run against the new vault's App state, and blocks saves until the new
    // workspace is in place.
    if (!(await _prepareVaultSwitch())) return; // kept unsaved edits
    let nodes;
    try {
      nodes = await api.openVault(vaultId);
    } catch (err) {
      await _abortVaultSwitch();
      throw err;
    }
    _dropOldVaultSaves();
    // Clear per-vault in-memory bookmarks (see _applyOpenedVault) so
    // previous-vault paths don't linger after the switch.
    if (state.bookmarks && typeof state.bookmarks.clear === 'function') state.bookmarks.clear();
    state.activeVaultId = vaultId;
    state.vaultOpen = true;
    // Before _bootPlugins below, which reads it.
    state.activeVaultPath = '';
    if (typeof api.listVaults === 'function') {
      try {
        const hit = ((await api.listVaults()) || []).find(v => v && v.id === vaultId);
        if (hit) state.activeVaultPath = hit.path;
      } catch (err) { console.warn('[cli] listVaults failed:', err); }
    }
    if (state.activeVaultPath && typeof updateVaultNameLabel === 'function') updateVaultNameLabel(state.activeVaultPath);
    VAULT = nodes.map(n => toVaultNode(n, null));
    try {
      await _loadAndApplyVaultConfig();
    } finally {
      state.vaultSwitching = false;
    }
    // Boot the NEW vault's plugins after the vault is open and per-vault config
    // is loaded (same ordering as the cold-start reopen in main.js). Failure
    // here is non-fatal: _bootPlugins is internally try/catch-guarded, this is
    // belt-and-suspenders so a plugin load error never surfaces as an
    // "open vault failed" toast.
    try { await _bootPlugins(); } catch (e) { console.warn('[cli] boot plugins failed:', e); }
    renderFileTree();
    renderTabs();
    // Shown when the app started without a vault, and then not dismissable.
    if (typeof closeVaultManager === 'function') closeVaultManager(true);
  } catch (err) {
    showToast(I18n.t('toast.cli_open_vault_failed', { reason: err.message || err.code || err }));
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

// Command ids the CLI socket is allowed to invoke. DEFAULT-DENY: any local
// process that can reach the socket can send a cli://command, so this is a
// trust boundary — only navigation / search / view-toggle commands are exposed.
// Destructive or file-mutating actions (delete, close-pane, rename, etc.) are
// intentionally absent; open-file / open-vault / search have their own dedicated
// verbs and don't go through here. Keep this list conservative; a new command
// added elsewhere is denied here until explicitly listed.
const _CLI_ALLOWED_COMMANDS = new Set([
  'open-quick-switcher',
  'open-command-palette',
  'open-settings',
  'toggle-reading-view',
  'toggle-left-sidebar',
  'toggle-right-sidebar',
  'open-graph-view',
  'search-in-vault',
  'open-daily-note',
  'open-weekly-note',
  'open-monthly-note',
  'open-quarterly-note',
  'open-prev-periodic-note',
  'open-next-periodic-note',
  'create-new-note',
  'new-tab',
  'split-right',
  'split-down',
]);

function _handleCliCommand(payload) {
  const { id } = payload || {};
  if (!id) return;
  if (!_CLI_ALLOWED_COMMANDS.has(id)) {
    console.warn(`[cli] blocked non-allowlisted command id: ${id}`);
    return;
  }
  handleAction(id, null);
}

// cli:// verb routing — ONE dispatch table shared by the live listener and the
// cold-start replay, so both route identically AND both get the vault-switch
// in-flight gating (the replay path previously open-coded the chain without it).
const _CLI_HANDLERS = {
  'cli://open-file': (p) => _handleCliOpenFile(p || {}),
  'cli://search':    (p) => _handleCliSearch(p || {}),
  'cli://command':   (p) => _handleCliCommand(p || {}),
  // jasper:// deep links (deep_link.js; guarded for fixtures that omit it).
  'cli://deep-link': (p) => (typeof handleDeepLinkAction === 'function' ? handleDeepLinkAction(p || {}) : undefined),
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
  // The switch failed or the user kept unsaved text: the old vault may well
  // have a note of the same name. (A deep link switches by itself.)
  if (name !== 'cli://deep-link' && payload && payload.vault_id
      && state.activeVaultId && payload.vault_id !== state.activeVaultId) return;
  handler(payload);
}

// Subscribe to `cli://...` events.
function registerCliListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  for (const name of ['cli://open-vault', ...Object.keys(_CLI_HANDLERS)]) {
    listenThisWindow(name, (event) => _dispatchCliEvent(name, event && event.payload));
  }
}

// Replay any pending CLI events resolved from cold-start argv. Resolves true
// when there were any.
async function _replayPendingCliEvents() {
  if (!window.__TAURI__) return false;
  let events;
  try {
    events = await api.takePendingCliEvents();
  } catch (err) {
    return false;
  }
  for (const [name, payload] of events || []) {
    let parsed;
    try { parsed = JSON.parse(payload); } catch (_) { parsed = payload; }
    await _dispatchCliEvent(name, parsed);
  }
  return !!events?.length;
}

// Flush every pending debounced write (editor, canvas, hotkeys, workspace,
// vault-config) — the ONE place that knows the full set. Awaited before any
// vault switch (so the OLD vault's config debounces land against the OLD
// vault, not the incoming one) AND at window close. Does NOT tear down
// plugins: vault switch orchestrates its own shutdown→boot, and quit adds
// shutdown via _flushAllPendingSaves below.
async function flushAllDebouncedSaves() {
  try {
    await Promise.all([
      flushEditorSavesNow(),
      flushAllCanvasSavesNow(),
      flushHotkeysNow(),
      flushWorkspaceNow(),
      flushVaultConfigNow(),
    ]);
  } catch (err) {
    console.warn('[flush] debounced save flush failed:', err);
  }
}

function _hasUnsavedText() {
  return (typeof hasHeldConflicts === 'function' && hasHeldConflicts())
    || _anyTabDirty(state.workspace && state.workspace.root);
}

// After a flush: true when nothing is left unsaved, or the user agreed to drop
// what could not be written (disk full, permissions). Every save path catches
// its own error and only toasts, so without this a quit or vault switch
// silently discarded the text of a failed save.
// Async: Tauri's dialog plugin makes window.confirm return a Promise.
async function _confirmDiscardUnsaved() {
  if (!_hasUnsavedText()) return true;
  try {
    return (await window.confirm(I18n.t('unsaved.discard_confirm'))) === true;
  } catch (err) {
    console.warn('[quit] discard prompt failed, keeping the text:', err);
    return false;
  }
}

// Flush every pending write before the window closes, plus tear down plugins.
async function _flushAllPendingSaves() {
  await flushAllDebouncedSaves();
  await _runQuitHandlers();
}

async function _runQuitHandlers() {
  // Workspace 'quit' goes out after the app's own saves and before plugins
  // unload, so a handler still has a live plugin to clean up with. This is
  // the awaited close path; a bare beforeunload listener would not be.
  try { await window.__pluginApp?._triggerQuit?.(); } catch (err) { console.warn('[quit] plugin quit handlers failed:', err); }
  try { await _shutdownPlugins(); } catch (err) { console.warn('[quit] plugin shutdown failed:', err); }
}

// Wire the appWindow onCloseRequested handler.
function registerCloseFlush() {
  const winApi = window.__TAURI__ && window.__TAURI__.window;
  if (!winApi || typeof winApi.getCurrentWindow !== 'function') {
    // Fallback ONLY for the non-Tauri (browser/headless) path. The real flush
    // is the awaited onCloseRequested handler below; this beforeunload is
    // fire-and-forget (async flush may not settle before unload). Keep the
    // Tauri path — don't "simplify" by collapsing to beforeunload alone.
    window.addEventListener('beforeunload', () => { _flushAllPendingSaves(); });
    return;
  }
  const appWindow = winApi.getCurrentWindow();
  let closing = false;
  const popout = !!state.isFloatingWindow;
  // A pop-out's owner may be waiting for it; every step is reported.
  let phase = 'saving';
  const say = (next) => {
    phase = next;
    if (popout) return api.popoutCloseReply(next).catch(err => console.warn('[popout] close reply failed:', err));
  };
  appWindow.onCloseRequested(async (event) => {
    // Always: Tauri destroys the window when a handler returns without it, so
    // a second click while the first was still saving dropped the text.
    event.preventDefault();
    if (closing) { say(phase); return; }
    closing = true;
    const keep = async () => { await say('kept'); closing = false; };
    say('saving');
    // Pop-outs save through this window's session, so they go first.
    if (typeof closePopouts === 'function' && !(await closePopouts())) return keep();
    await flushAllDebouncedSaves();
    if (_hasUnsavedText()) say('asking');
    if (!(await _confirmDiscardUnsaved())) {
      if (!popout && typeof reopenPopouts === 'function') reopenPopouts();
      return keep();
    }
    if (popout) { say('saving'); await reportPopout(); }
    await _runQuitHandlers();
    await appWindow.destroy();
  }).catch(err => console.warn('[quit] onCloseRequested wiring failed:', err));
}
