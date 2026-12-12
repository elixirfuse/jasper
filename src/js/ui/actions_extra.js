/* ═══════════════════════════════════════════════════════
   JASPER UI — actions_extra.js
   Commands split out of actions.js (which is past the ~400-line
   guideline): editor font size, Reading view / Editing view /
   Source mode switching, and the right-to-left interface toggle.
   handleAction's default branch forwards here.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Editor font size (Mod+= / Mod+- / Mod+0) ───────────
// Writes the per-vault `font_size` (validated 8..=72 by vault_config.rs) and
// the --font-size-editor var. Never --font-size: that is UI chrome.
const EDITOR_FONT_MIN = 8;
const EDITOR_FONT_MAX = 72;
const EDITOR_FONT_DEFAULT = 16;

function _currentEditorFontSize() {
  const n = Number(state.vaultConfig && state.vaultConfig.font_size);
  return Number.isFinite(n) && n > 0 ? n : EDITOR_FONT_DEFAULT;
}

// delta: +1 / -1, or null to reset. Returns the applied size.
function adjustEditorFontSize(delta) {
  const next = delta === null
    ? EDITOR_FONT_DEFAULT
    : Math.min(EDITOR_FONT_MAX, Math.max(EDITOR_FONT_MIN, _currentEditorFontSize() + delta));
  document.documentElement.style.setProperty('--font-size-editor', next + 'px');
  const slider = document.getElementById('font-size-slider');
  if (slider) slider.value = next;
  const readout = document.getElementById('font-size-value');
  if (readout) readout.textContent = next + 'px';
  if (state.vaultConfig) {
    if (typeof _setVaultConfigKey === 'function' && window.__TAURI__) {
      _setVaultConfigKey('font_size', next);
    } else {
      state.vaultConfig.font_size = next;
    }
  }
  return next;
}

// ── View modes ──────────────────────────────────────────
// Reading view = tab.readingView. Editing view (live preview) vs Source mode =
// tab.sourceMode; when unset, a tab follows the vault's default_edit_mode.
function _tabIsSourceMode(tab) {
  if (tab.sourceMode != null) return !!tab.sourceMode;
  return !!(state.vaultConfig && state.vaultConfig.default_edit_mode === 'source');
}

// Called by the md view mount after the CM6 editor is (re)mounted.
function _applySourceMode(leafId, tab, handle) {
  const source = _tabIsSourceMode(tab);
  const content = _leafEl(leafId, 'editor-content');
  if (content) {
    content.classList.toggle('is-source-mode', source);
    content.classList.toggle('is-live-preview', !source);
  }
  if (handle && typeof handle.reconfigure === 'function') {
    handle.reconfigure({ mode: source ? 'source' : 'live' });
  }
}

// The vault's default_edit_mode changed (Settings or an app.json hot-reload):
// re-run _applySourceMode on every mounted editor so tabs without an explicit
// per-tab choice switch now, not only after their next remount. Tabs with
// tab.sourceMode set are unaffected (_tabIsSourceMode prefers it); reading-view
// panes have no visible editor to switch.
function reapplyDefaultEditMode() {
  if (typeof editorHandles === 'undefined' || !state.workspace) return;
  editorHandles.forEach((handle, leafId) => {
    const leaf = findNodeById(state.workspace.root, leafId);
    const tab = leaf && leaf.tabs ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    if (!tab || tab.type !== 'md' || tab.readingView) return;
    _applySourceMode(leafId, tab, handle);
  });
  updateViewModeStatus();
}

// mode: 'reading' | 'editing' | 'source'.
function setViewMode(mode) {
  const tab = _activeTab();
  if (!tab || tab.type !== 'md' || tab.path == null) return false;
  if (mode === 'reading') {
    if (!tab.readingView) tab._renderedHtml = null;
    tab.readingView = true;
  } else {
    tab.readingView = false;
    tab.sourceMode = mode === 'source';
  }
  renderEditorForActiveTab();
  updateViewModeStatus();
  return true;
}

function _currentViewMode(tab) {
  if (tab.readingView) return 'reading';
  return _tabIsSourceMode(tab) ? 'source' : 'editing';
}

// Direct Reading <-> Source switch (skips the live-preview Editing view).
function toggleReadingSource() {
  const tab = _activeTab();
  if (!tab) return false;
  return setViewMode(tab.readingView ? 'source' : 'reading');
}

// Status-bar indicator (honors Settings > Interface "Show editing mode").
function updateViewModeStatus() {
  const el = document.getElementById('view-mode-status');
  if (!el) return;
  const tab = typeof _activeTab === 'function' ? _activeTab() : null;
  const show = !!(tab && tab.type === 'md' && tab.path != null)
    && !(state.vaultConfig && state.vaultConfig.show_edit_mode_status === false);
  el.classList.toggle('hidden', !show);
  if (!show) return;
  const key = 'view_mode.' + _currentViewMode(tab);
  el.textContent = I18n.t(key);
  el.dataset.mode = _currentViewMode(tab);
}

// Click on the indicator cycles Reading -> Editing -> Source -> Reading.
function cycleViewMode() {
  const tab = _activeTab();
  if (!tab) return;
  const order = ['reading', 'editing', 'source'];
  setViewMode(order[(order.indexOf(_currentViewMode(tab)) + 1) % order.length]);
}

// ── Right-to-left interface ─────────────────────────────
// None of the 13 shipped locales is RTL; the explicit per-vault
// `rtl_interface` toggle (Settings > Interface) is the switch. A future RTL
// locale is listed here so 'auto' picks it up without another code change.
const RTL_LOCALES = new Set(['ar', 'he', 'fa', 'ur']);

function applyInterfaceDirection(settings) {
  const cfg = settings || state.vaultConfig || {};
  const rtl = cfg.rtl_interface === true || RTL_LOCALES.has(I18n.currentLocale);
  document.documentElement.setAttribute('dir', rtl ? 'rtl' : 'ltr');
  return rtl;
}

document.addEventListener('change', e => {
  if (e.target && e.target.id === 'setting-rtl-interface') {
    const on = !!e.target.checked;
    if (state.vaultConfig) {
      if (typeof _setVaultConfigKey === 'function' && window.__TAURI__) _setVaultConfigKey('rtl_interface', on);
      else state.vaultConfig.rtl_interface = on;
    }
    applyInterfaceDirection(Object.assign({}, state.vaultConfig || {}, { rtl_interface: on }));
  }
});

// ── Dispatcher (handleAction default branch) ────────────
// Returns true when the action was handled here.
function handleExtraAction(action, btn) {
  switch (action) {
    case 'open-local-graph':   openLocalGraph(); return true;
    case 'toggle-zen-mode':         toggleZenMode(); return true;
    case 'start-presentation':      startPresentation(); return true;
    case 'save-workspace-layout':   saveWorkspaceLayout(); return true;
    case 'load-workspace-layout':   loadWorkspaceLayout(); return true;
    case 'delete-workspace-layout': deleteWorkspaceLayout(); return true;
    case 'increase-font-size': adjustEditorFontSize(1); return true;
    case 'decrease-font-size': adjustEditorFontSize(-1); return true;
    case 'reset-font-size':    adjustEditorFontSize(null); return true;
    case 'open-reading-view':  setViewMode('reading'); return true;
    case 'open-editing-view':  setViewMode('editing'); return true;
    case 'open-source-mode':   setViewMode('source'); return true;
    case 'toggle-reading-source': toggleReadingSource(); return true;
    case 'cycle-view-mode':    cycleViewMode(); return true;
    case 'merge-selected-notes':
      if (typeof startMergeSelectedNotes === 'function') startMergeSelectedNotes();
      return true;
    case 'note-composer-merge-file':
      if (typeof startMergeCurrentFile === 'function') startMergeCurrentFile();
      return true;
    case 'note-composer-extract-selection':
      if (typeof startExtractSelection === 'function') startExtractSelection();
      return true;
    case 'note-composer-extract-heading':
      if (typeof startExtractHeading === 'function') startExtractHeading();
      return true;
    case 'unique-note-create':
      if (typeof createUniqueNote === 'function') createUniqueNote({ newTab: !!(btn && btn._modClick) });
      return true;
    case 'unique-note-insert-link':
      if (typeof insertUniqueInternalLink === 'function') insertUniqueInternalLink();
      return true;
    case 'random-note-open':
      if (typeof openRandomNote === 'function') openRandomNote({ newTab: !!(btn && btn._modClick) });
      return true;
    case 'webviewer-open':
      if (typeof openWebViewerHome === 'function') openWebViewerHome();
      return true;
    case 'webviewer-search':
      if (typeof openWebViewerSearchPrompt === 'function') openWebViewerSearchPrompt();
      return true;
    case 'webviewer-toggle-reader':
      if (typeof toggleActiveWebViewerReader === 'function') toggleActiveWebViewerReader();
      return true;
    case 'webviewer-focus-address-bar':
      if (typeof focusActiveWebViewerAddressBar === 'function') focusActiveWebViewerAddressBar();
      return true;
    case 'webviewer-save-to-vault':
      if (typeof saveActiveWebViewerToVault === 'function') saveActiveWebViewerToVault();
      return true;
    case 'webviewer-zoom-in':
      if (typeof zoomActiveWebViewer === 'function') zoomActiveWebViewer(0.1);
      return true;
    case 'webviewer-zoom-reset':
      if (typeof zoomActiveWebViewer === 'function') zoomActiveWebViewer(null);
      return true;
    case 'webviewer-zoom-out':
      if (typeof zoomActiveWebViewer === 'function') zoomActiveWebViewer(-0.1);
      return true;
    case 'webviewer-open-history':
      if (typeof openWebViewerHistoryPanel === 'function') openWebViewerHistoryPanel();
      return true;
    default:
      if (typeof handleEditorCommand === 'function' && handleEditorCommand(action)) return true;
      return false;
  }
}

// Graph scoped to the active note. One local-graph tab per pane, re-centred on
// whatever note it is opened from.
function openLocalGraph() {
  const leaf = _activeLeaf();
  const note = leaf.tabs.find(t => t.id === leaf.activeTabId);
  const center = note?.type === 'md' ? note.path : null;
  if (!center) return;
  let tab = leaf.tabs.find(t => t.type === 'graph' && t.center);
  if (!tab) {
    tab = { id: _nextWorkspaceId('tab-graph'), type: 'graph', icon: 'graph' };
    leaf.tabs.push(tab);
  }
  tab.center = center;
  tab.title = `${I18n.t('view.local_graph_title')}: ${displayName(center)}`;
  leaf.activeTabId = tab.id;
  renderTabs(leaf.id);
  renderEditorForActiveTab(leaf.id);
  requestSaveWorkspace();
}
