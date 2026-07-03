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
  _vaultConfigSaveTimer = setTimeout(() => {
    api.saveVaultConfig().catch(err => {
      console.warn('[vaultConfig] saveVaultConfig failed:', err);
    });
  }, VAULT_CONFIG_SAVE_DEBOUNCE_MS);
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

  // ── Tab bar clicks (delegated)
  $('tab-bar')?.addEventListener('click', e => {
    const tab = e.target.closest('.tab');
    if (!tab) return;
    const closeBtn = e.target.closest('.tab-close');
    if (closeBtn) {
      const tabId = tab.dataset.tab;
      state.tabs = state.tabs.filter(t => t.id !== tabId);
      if (state.activeTabId === tabId && state.tabs.length) {
        state.activeTabId = state.tabs[state.tabs.length - 1].id;
      }
      renderTabs();
      renderEditorForActiveTab();
    } else {
      state.activeTabId = tab.dataset.tab;
      renderTabs();
      renderEditorForActiveTab();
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

  // ── Resize handle
  setupResize();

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
      const id = 'tab-' + Date.now();
      state.tabs.push({ id, title: 'New tab', type: 'empty' });
      state.activeTabId = id;
      renderTabs();
      renderEditorForActiveTab();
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
      const existing = state.tabs.find(t => t.type === 'graph');
      if (existing) {
        state.activeTabId = existing.id;
      } else {
        const id = 'tab-graph-' + Date.now();
        state.tabs.push({ id, title: 'Graph view', type: 'graph', icon: 'graph' });
        state.activeTabId = id;
      }
      renderTabs();
      renderEditorForActiveTab();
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
      const id = 'tab-canvas-' + Date.now();
      state.tabs.push({ id, title: name, type: 'canvas', icon: 'canvas' });
      state.activeTabId = id;
      renderTabs();
      renderEditorForActiveTab();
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
        const r = btn.getBoundingClientRect();
        showContextMenu(r.left, r.bottom + 4, [
          { label: 'Close' },
          { label: 'Close others' },
          { label: 'Close all' },
          null,
          { label: 'Split right' },
          { label: 'Split down' },
          null,
          { label: 'Move to new window' },
          { label: 'Pin' },
        ]);
      }
      break;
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
