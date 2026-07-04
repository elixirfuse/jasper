/* ═══════════════════════════════════════════════════════
   JASPER UI — actions.js
   Event wiring: delegated clicks, keyboard shortcuts, the
   central data-action dispatcher, and the panel resize drag.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Settings persist helpers ───────────────────────────
// Global settings (EH-0009): fire-and-forget write of state.settings.
// Skipped silently when called outside the Tauri runtime (headless tests).
function _persistSettings() {
  if (!state.settings) return;
  api.setSettings(state.settings).catch(err => {
    console.warn('[settings] setSettings failed:', err);
  });
}

// Per-vault config (EH-0015 §2): debounced flush to .jasper/{appearance,app}.json.
// Mirrors Obsidian's renderer-side `requestSaveConfig` (1s trailing debounce):
// a burst of setVaultConfig() updates coalesces into a single disk write so
// dragging the font-size slider doesn't hammer the filesystem. Skipped silently
// outside the Tauri runtime (headless tests) or when no vault is open.
const VAULT_CONFIG_SAVE_DEBOUNCE_MS = 1000;
let _vaultConfigSaveTimer = null;
function _requestSaveVaultConfig() {
  if (!window.__TAURI__) return;
  clearTimeout(_vaultConfigSaveTimer);
  _vaultConfigSaveTimer = setTimeout(_flushVaultConfigToBackend, VAULT_CONFIG_SAVE_DEBOUNCE_MS);
}

function _flushVaultConfigToBackend() {
  api.saveVaultConfig().catch(err => {
    console.warn('[vaultConfig] saveVaultConfig failed:', err);
  });
}

// Immediately flush any pending debounced vault-config save against the
// CURRENTLY active vault, cancelling the timer. Call this before switching to
// a different vault (e.g. `cli://open-vault`) — otherwise a pending
// appearance/delete-mode change made in the outgoing vault's debounce window
// fires only after the switch, when Rust's active_vault_config already
// points at the new vault, silently losing the change (or misdirecting the
// save at the wrong vault). Mirrors flushHotkeysNow()/flushWorkspaceNow().
function flushVaultConfigNow() {
  if (!window.__TAURI__) return;
  if (_vaultConfigSaveTimer === null) return;
  clearTimeout(_vaultConfigSaveTimer);
  _vaultConfigSaveTimer = null;
  _flushVaultConfigToBackend();
}

// Update one per-vault config key in Rust memory (immediate UI consistency) and
// schedule a debounced flush. No-op outside the Tauri runtime or with no vault.
function _setVaultConfigKey(key, value) {
  if (!window.__TAURI__ || !state.vaultConfig) return;
  state.vaultConfig[key] = value;
  api.setVaultConfig(key, value).catch(err => {
    console.warn('[vaultConfig] setVaultConfig failed:', err);
  });
  _requestSaveVaultConfig();
}

// Fetch the newly-open vault's per-vault config and apply its appearance
// immediately. Shared by every vault-open path (auto-open on startup, the
// "Open vault" placeholder button) so none of them forget it — without this,
// state.vaultConfig stays null and every appearance/delete-mode change from
// that session silently fails to persist (`_setVaultConfigKey` no-ops on a
// null vaultConfig). Safe outside Tauri / on failure: leaves the stylesheet
// defaults in place.
async function _loadAndApplyVaultConfig() {
  if (!window.__TAURI__) return;
  try {
    const cfg = await api.getVaultConfig();
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);
  } catch (err) {
    console.warn('[vaultConfig] getVaultConfig failed:', err);
  }
  // Load the per-vault hotkey registry (EH-0016) alongside the config so every
  // vault-open path picks up its keybindings. Non-fatal on failure: defaults
  // stay in place.
  await loadHotkeys();
  // Load the per-vault workspace split-tree (EH-0013) the same way, then
  // re-render so a saved multi-pane layout appears immediately on open.
  // loadWorkspace/requestSaveWorkspace/flushWorkspaceNow live in views.js (not
  // here) so every fixture that loads views.js to exercise
  // openFileInEditor/closeActiveTab/setLeftPanel has them available too.
  await loadWorkspace();
  renderWorkspaceTree();
}

// ── Search panel (EH-0010) ──────────────────────────────
// Debounce delay (ms) before firing the backend search.
const SEARCH_DEBOUNCE_MS = 200;
let _searchTimer = null;

// Render a SearchHit[] (or a plain string message) into #search-results.
// Clicking a result calls openFileInEditor and scrolls to the matched line.
function renderSearchResults(hitsOrMsg) {
  const container = $('search-results');
  if (!container) return;

  if (typeof hitsOrMsg === 'string') {
    container.innerHTML = '';
    container.className = 'empty-state';
    container.textContent = hitsOrMsg;
    return;
  }

  const hits = hitsOrMsg;
  if (hits.length === 0) {
    container.innerHTML = '';
    container.className = 'empty-state';
    container.textContent = 'No results';
    return;
  }

  container.className = 'search-results-list';
  container.innerHTML = '';
  hits.forEach(hit => {
    const el = document.createElement('div');
    el.className = 'search-result-item';
    el.dataset.path = hit.rel_path;
    el.dataset.lineNo = String(hit.line_no);

    // Display: short filename + path context + snippet
    const parts = hit.rel_path.split('/');
    const fname = parts[parts.length - 1].replace(/\.md$/, '');
    const dir   = parts.length > 1 ? parts.slice(0, -1).join('/') : '';

    el.innerHTML =
      `<div class="sr-file">${_escHtml(fname)}` +
      (dir ? `<span class="sr-dir"> ${_escHtml(dir)}</span>` : '') +
      `</div>` +
      (hit.snippet ? `<div class="sr-snippet">${_escHtml(hit.snippet)}</div>` : '');

    el.addEventListener('click', () => {
      openFileInEditor(fname, hit.rel_path, hit.line_no);
    });
    container.appendChild(el);
  });
}

// Minimal HTML entity escaping for untrusted vault text.
function _escHtml(str) {
  return str.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

// Bind the search panel input and wire debounced backend calls.
// Also wires the search-filter button toggle.
function _bindSearchInput() {
  const input = $('panel-search-input');
  if (!input) return;

  input.addEventListener('input', () => {
    clearTimeout(_searchTimer);
    const q = input.value.trim();
    if (!q) {
      renderSearchResults('Type to search');
      return;
    }
    _searchTimer = setTimeout(() => _runSearch(q), SEARCH_DEBOUNCE_MS);
  });

  // Toggle the options panel when the filter button is clicked.
  document.addEventListener('click', e => {
    const btn = e.target.closest('.search-filter-btn');
    if (!btn) return;
    const panel = $('search-options-panel');
    if (panel) panel.classList.toggle('visible');
  });
}

// Fire the backend search and render results or an error message.
async function _runSearch(query) {
  // Guard: outside Tauri runtime the api wrapper will throw.
  if (!window.__TAURI__) {
    renderSearchResults('Search requires the Tauri runtime.');
    return;
  }
  try {
    const hits = await api.searchVault(query);
    renderSearchResults(hits);
  } catch (err) {
    renderSearchResults('Search failed: ' + (err.message || err.code || String(err)));
  }
}

// ── Event bindings ──────────────────────────────────────
function bindEvents() {
  // ── SINGLE delegated click handler for ALL data-action buttons
  document.addEventListener('click', e => {
    // Context menu dismiss
    if (!e.target.closest('.context-menu')) hideContextMenu();

    const btn = e.target.closest('[data-action]');
    if (!btn) return;
    const action = btn.dataset.action;

    // Settings nav items handled separately below
    if (btn.classList.contains('settings-nav-item')) return;

    handleAction(action, btn);
  });

  // ── Settings nav (needs its own delegation for active state)
  document.addEventListener('click', e => {
    const btn = e.target.closest('.settings-nav-item');
    if (!btn) return;
    $$('.settings-nav-item').forEach(b => b.classList.remove('active'));
    btn.classList.add('active');
    state.activeSettingsTab = btn.dataset.tab;
    renderSettingsPanel(btn.dataset.tab);
  });

  // ── Tab bar clicks (delegated; scoped to whichever leaf's tab-bar was
  // clicked — every pane clones its own #workspace-leaf-template, so
  // .tab-bar is never a globally-unique id).
  document.addEventListener('click', e => {
    const tab = e.target.closest('.tab');
    if (!tab) return;
    const leafEl = tab.closest('.workspace-leaf');
    const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    const leaf = findNodeById(state.workspace.root, leafId);
    if (!leaf) return;
    state.workspace.activeLeafId = leafId; // clicking a pane's tabs focuses that pane
    const closeBtn = e.target.closest('.tab-close');
    if (closeBtn) {
      closeTabInLeaf(state.workspace, leafId, tab.dataset.tab);
      _afterTreeMutation(leafId);
    } else {
      leaf.activeTabId = tab.dataset.tab;
      renderTabs(leafId);
      renderEditorForActiveTab(leafId);
    }
    requestSaveWorkspace();
  });

  // ── Pane focus tracking (EH-0013): clicking anywhere inside a leaf makes
  // it the active pane for hotkeys/global commands and the (singular)
  // footer status bar.
  document.addEventListener('mousedown', e => {
    const leafEl = e.target.closest('.workspace-leaf');
    if (!leafEl) return;
    const leafId = leafEl.dataset.leafId;
    if (leafId && leafId !== state.workspace.activeLeafId) {
      state.workspace.activeLeafId = leafId;
      updateWordCount();
      updateBacklinkCount();
      requestSaveWorkspace();
    }
  });

  // ── Modal backdrop clicks
  $('quick-switcher-modal')?.addEventListener('click', e => {
    if (e.target === $('quick-switcher-modal')) closeQuickSwitcher();
  });
  $('command-palette-modal')?.addEventListener('click', e => {
    if (e.target === $('command-palette-modal')) closeCommandPalette();
  });
  $('new-note-modal')?.addEventListener('click', e => {
    if (e.target === $('new-note-modal')) closeNewNoteModal();
  });
  $('settings-modal')?.addEventListener('click', e => {
    if (e.target === $('settings-modal')) closeSettings();
  });

  // ── Input events
  $('qs-input')?.addEventListener('input', e => renderQuickSwitcherResults(e.target.value));
  $('cp-input')?.addEventListener('input', e => renderCommandResults(e.target.value));
  $('new-note-input')?.addEventListener('keydown', e => { if (e.key === 'Enter') confirmNewNote(); });
  // CM6 editor fires its own onChange (see views.js mountEditor); no
  // contenteditable input listener is needed.

  // ── Search panel: debounced live search (EH-0010)
  _bindSearchInput();

  // ── Keyboard shortcuts (EH-0016)
  // Single registry-driven matcher replaces the previously-hardcoded if-chain.
  // The registry lives in hotkeys.js (state.hotkeys); dispatchCommand applies
  // the input guard (bare keys don't fire from text inputs) and returns the
  // matched command id, which handleAction dispatches. Escape still closes any
  // open modal/context-menu regardless of the registry.
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape') {
      closeSettings();
      closeQuickSwitcher();
      closeCommandPalette();
      closeNewNoteModal();
      hideContextMenu();
      return;
    }
    // Always suppress the native window/tab-close accelerator on Cmd/Ctrl+W,
    // independent of whatever command 'close-tab' is currently bound to (or
    // even if it's been unbound) — matches the always-on guard this replaced.
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'w') e.preventDefault();
    const cmd = dispatchCommand(e);
    if (cmd) {
      e.preventDefault();
      handleAction(cmd, null);
    }
  });

  // ── Resize handles
  setupResize();
  setupSplitResize();

  // ── Tooltips
  setupTooltips();

  // ── Appearance settings (color/font-size) — apply live + persist
  // Appearance is per-vault (EH-0015 §2): updates go to state.vaultConfig via
  // setVaultConfig (Rust memory) and are flushed to disk by a 1s debounced
  // saveVaultConfig. Live CSS vars are applied immediately.
  document.addEventListener('change', e => {
    if (e.target.type === 'color') {
      document.documentElement.style.setProperty('--accent', e.target.value);
      document.documentElement.style.setProperty('--toggle-on', e.target.value);
      _setVaultConfigKey('accent_color', e.target.value);
    }
    if (e.target.id === 'font-size-slider') {
      document.documentElement.style.setProperty('--font-size', e.target.value + 'px');
      // font_size is stored as a number (matches Rust u32).
      _setVaultConfigKey('font_size', Number(e.target.value));
    }
    // Vim keymap toggle (EH-0010): reconfigure the live CM6 editor + persist.
    if (e.target.id === 'setting-vim-mode') {
      toggleVimMode(e.target.checked);
    }
    // Deleted-files mode (EH-0009): per-vault, persisted to app.json.
    if (e.target.id === 'delete-mode-select') {
      _setVaultConfigKey('delete_mode', e.target.value);
    }
    // CLI enable toggle (EH-0006): spawn/stop the socket daemon on the backend.
    if (e.target.id === 'setting-cli-enabled') {
      if (state.settings) state.settings.cli = e.target.checked;
      api.setCliEnabled(e.target.checked).catch(err => {
        showToast(`CLI toggle failed: ${err.message || err.code || err}`);
      });
    }
  });

  // ── Register-CLI button (EH-0006) ─────────────────────
  // Delegated click so it survives settings-panel re-renders.
  document.addEventListener('click', e => {
    const btn = e.target.closest('#setting-register-cli');
    if (!btn) return;
    btn.disabled = true;
    api.registerCli()
      .then(path => showToast(`CLI registered: ${path}`))
      .catch(err => showToast(`Register CLI failed: ${err.message || err.code || err}`))
      .finally(() => { btn.disabled = false; });
  });
}

// ── Central action handler ──────────────────────────────
function handleAction(action, btn) {
  switch (action) {

    // ── Sidebar / panel toggles
    case 'toggle-left-sidebar':
      setLeftPanel(!state.leftPanelOpen);
      break;

    case 'toggle-panel': {
      const panel = btn?.dataset?.panel;
      if (!panel) break;
      if (state.activePanel === panel && state.leftPanelOpen) {
        setLeftPanel(false);
        $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
      } else {
        setLeftPanel(true);
        state.activePanel = panel;
        $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
        btn.classList.add('active');
        $$('.panel-view').forEach(v => v.classList.remove('active'));
        const panelEl = $('panel-' + panel);
        if (panelEl) panelEl.classList.add('active');
      }
      break;
    }

    case 'new-tab': {
      const id = _nextWorkspaceId('tab');
      const leaf = _activeLeaf();
      leaf.tabs.push({ id, title: 'New tab', type: 'empty' });
      leaf.activeTabId = id;
      renderTabs();
      renderEditorForActiveTab();
      requestSaveWorkspace();
      break;
    }

    // ── Ribbon actions
    case 'create-new-note':
      openNewNoteModal();
      break;

    case 'open-quick-switcher':
      openQuickSwitcher();
      break;

    case 'open-graph-view': {
      // Graph view opens as a new tab
      const leaf = _activeLeaf();
      const existing = leaf.tabs.find(t => t.type === 'graph');
      if (existing) {
        leaf.activeTabId = existing.id;
      } else {
        const id = _nextWorkspaceId('tab-graph');
        leaf.tabs.push({ id, title: 'Graph view', type: 'graph', icon: 'graph' });
        leaf.activeTabId = id;
      }
      renderTabs();
      renderEditorForActiveTab();
      requestSaveWorkspace();
      break;
    }

    case 'create-canvas': {
      const date = new Date().toISOString().slice(0,10);
      const name = `Canvas ${date}`;
      const fileName = name + '.canvas';
      if (!VAULT.find(f => f.name === fileName)) {
        VAULT.push({ type: 'file', name: fileName, depth: 0 });
        renderFileTree();
      }
      const id = _nextWorkspaceId('tab-canvas');
      const leaf = _activeLeaf();
      leaf.tabs.push({ id, title: name, type: 'canvas', icon: 'canvas' });
      leaf.activeTabId = id;
      renderTabs();
      renderEditorForActiveTab();
      requestSaveWorkspace();
      break;
    }

    case 'open-daily-note': {
      const today = new Date().toISOString().slice(0,10);
      const noteName = `Daily Note ${today}.md`;
      const displayName = `Daily Note ${today}`;
      if (!VAULT.find(f => f.name === noteName)) {
        VAULT.push({ type: 'file', name: noteName, depth: 0 });
        renderFileTree();
      }
      openFileInEditor(displayName);
      break;
    }

    case 'open-command-palette':
      openCommandPalette();
      break;

    case 'show-toast':
      showToast(btn?.dataset?.msg || 'Action triggered');
      break;

    // ── Reading view toggle
    case 'toggle-reading-view':
      toggleReadingView();
      break;

    // ── Settings
    case 'open-settings':
      openSettings();
      break;
    case 'close-settings':
      closeSettings();
      break;

    // ── Hotkey-bound commands wired up by §7 (EH-0016)
    case 'close-tab':
      closeActiveTab();
      break;

    case 'search-in-vault':
      // Open the left panel on the search view (mirrors toggle-panel's body).
      setLeftPanel(true);
      state.activePanel = 'search';
      $$('.header-icon[data-panel]').forEach(b => b.classList.remove('active'));
      const searchBtn = document.querySelector('.header-icon[data-panel="search"]');
      if (searchBtn) searchBtn.classList.add('active');
      $$('.panel-view').forEach(v => v.classList.remove('active'));
      const searchPanel = $('panel-search');
      if (searchPanel) searchPanel.classList.add('active');
      setTimeout(() => $('panel-search-input')?.focus(), 50);
      break;

    case 'toggle-bold':
      wrapSelection('**');
      break;

    case 'toggle-italic':
      wrapSelection('*');
      break;

    // ── New note dialog
    case 'cancel-new-note':
      closeNewNoteModal();
      break;
    case 'confirm-new-note':
      confirmNewNote();
      break;

    // ── Pane options menu
    case 'open-pane-menu':
      if (btn) {
        const leafEl = btn.closest('.workspace-leaf');
        const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
        const leaf = findNodeById(state.workspace.root, leafId);
        const tabId = leaf ? leaf.activeTabId : null;
        const activeTab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
        const r = btn.getBoundingClientRect();
        showContextMenu(r.left, r.bottom + 4, [
          { label: 'Close', action: () => {
            closeTabInLeaf(state.workspace, leafId, tabId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          } },
          { label: 'Close others', action: () => {
            closeOtherTabs(state.workspace, leafId, tabId);
            renderTabs(leafId);
            renderEditorForActiveTab(leafId);
            requestSaveWorkspace();
          } },
          { label: 'Close all', action: () => {
            closeAllTabsInLeaf(state.workspace, leafId);
            _afterTreeMutation(leafId);
            requestSaveWorkspace();
          } },
          null,
          { label: 'Split right', action: () => {
            splitLeaf(state.workspace, leafId, 'horizontal');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          { label: 'Split down', action: () => {
            splitLeaf(state.workspace, leafId, 'vertical');
            renderWorkspaceTree();
            requestSaveWorkspace();
          } },
          null,
          { label: 'Move to new window', action: () => showToast('Floating windows are not yet supported.') },
          {
            label: activeTab && activeTab.pinned ? 'Unpin' : 'Pin',
            action: () => { togglePinTab(state.workspace, leafId, tabId); requestSaveWorkspace(); },
          },
        ]);
      }
      break;

    // ── Split/close-pane commands (EH-0013 §6) — also reachable via the
    // .tab-split header button and hotkeys (hotkeys.js DEFAULT_HOTKEYS).
    case 'split-right':
    case 'split-down': {
      const leafEl = btn ? btn.closest('.workspace-leaf') : null;
      const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
      splitLeaf(state.workspace, leafId, action === 'split-right' ? 'horizontal' : 'vertical');
      renderWorkspaceTree();
      requestSaveWorkspace();
      break;
    }

    case 'close-pane': {
      const leafId = _activeLeaf().id;
      closeLeaf(state.workspace, leafId);
      // closeLeaf always structurally replaces/removes the leaf, so unmount
      // its CM6 instance unconditionally (unmountEditor is a no-op if there
      // was none) — otherwise it leaks in editorHandles forever.
      unmountEditor(leafId);
      renderWorkspaceTree();
      requestSaveWorkspace();
      break;
    }
  }
}

// ── Resize handle ─────────────────────────────────────────
function setupResize() {
  const handle = $('resize-handle');
  const panel  = $('left-panel');
  let dragging = false, startX, startW;

  handle.addEventListener('mousedown', e => {
    dragging = true;
    startX = e.clientX;
    startW = panel.offsetWidth;
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
  });

  document.addEventListener('mousemove', e => {
    if (!dragging) return;
    const newW = Math.max(150, Math.min(500, startW + e.clientX - startX));
    panel.style.width = newW + 'px';
  });

  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging = false;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
  });
}

// ── Split-tree resize handles (EH-0013) ──────────────────
// Separate, generic drag system for .workspace-split-handle elements (unlike
// setupResize() above, one fixed handle/one fixed panel) — a handle can sit
// between any two siblings of any .workspace-split, so it resolves the split
// node + its two neighboring panes from data-split-id/data-index at drag
// start. Percentage-based (not px): the child count of a split changes over
// the tree's lifetime, so a size is only ever meaningful as a share of its
// container. Sizes are mutated directly on state.workspace's tree during the
// drag, but the DOM is patched directly too (flex-basis on just the two
// affected panes) — never via renderWorkspaceTree(), which would tear down
// every live CM6 instance on every mousemove tick.
function setupSplitResize() {
  let dragging = null;

  document.addEventListener('mousedown', e => {
    const handle = e.target.closest('.workspace-split-handle');
    if (!handle) return;
    const splitNode = findNodeById(state.workspace.root, handle.dataset.splitId);
    if (!splitNode || splitNode.kind !== 'split') return;
    const index = parseInt(handle.dataset.index, 10);
    const containerEl = handle.parentElement;
    const paneEls = Array.from(containerEl.children)
      .filter(el => el.classList.contains('workspace-leaf') || el.classList.contains('workspace-split'));
    const direction = splitNode.direction;
    const rect = containerEl.getBoundingClientRect();
    dragging = {
      splitNode,
      index,
      direction,
      extent: direction === 'horizontal' ? rect.width : rect.height,
      startPos: direction === 'horizontal' ? e.clientX : e.clientY,
      startSizeA: splitNode.sizes[index],
      total: splitNode.sizes[index] + splitNode.sizes[index + 1],
      elA: paneEls[index],
      elB: paneEls[index + 1],
    };
    document.body.style.cursor = direction === 'horizontal' ? 'col-resize' : 'row-resize';
    document.body.style.userSelect = 'none';
  });

  document.addEventListener('mousemove', e => {
    if (!dragging) return;
    const pos = dragging.direction === 'horizontal' ? e.clientX : e.clientY;
    const deltaPercent = ((pos - dragging.startPos) / dragging.extent) * 100;
    // Always computed from the drag's fixed starting size (not the running
    // value), so repeated small moves never accumulate rounding drift.
    const sizeA = Math.max(
      MIN_PANE_PERCENT,
      Math.min(dragging.total - MIN_PANE_PERCENT, dragging.startSizeA + deltaPercent)
    );
    const sizeB = dragging.total - sizeA;
    dragging.splitNode.sizes[dragging.index] = sizeA;
    dragging.splitNode.sizes[dragging.index + 1] = sizeB;
    dragging.elA.style.flexBasis = sizeA + '%';
    dragging.elB.style.flexBasis = sizeB + '%';
  });

  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging = null;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    requestSaveWorkspace();
  });
}
