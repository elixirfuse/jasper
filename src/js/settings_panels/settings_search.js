/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_search.js
   Searchable settings + keyboard navigation for the settings modal.

   - #settings-search (sidebar) filters setting rows by label/description
     across every panel, grouped under the panel's nav title.
   - Cmd/Ctrl+F focuses the search box; Escape clears a non-empty search
     before a second Escape closes the modal; Up/Down move between nav items
     (activating them) and through search results; Enter on a result jumps to
     that setting in its own panel.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Panels whose rows can be rendered live inside the results list: every
// control is wired by id through document-delegated handlers
// (events_settings.js) and reflected by _applySettingsToPanel, so a moved row
// behaves exactly as in its own panel. Other panels (community plugins,
// keychain, hotkeys) need panel-specific init that assumes the whole panel is
// mounted, so their matches render as read-only "Show" rows that jump there.
const _LIVE_SEARCH_PANELS = new Set(['general', 'appearance', 'interface', 'editor', 'files', 'periodic-notes', 'core-plugins']);

let _settingsSearchQuery = '';
let _settingsSearchBound = false;

function _settingsSearchInput() {
  return document.getElementById('settings-search');
}

function isSettingsSearchActive() {
  return _settingsSearchQuery !== '';
}

// Clear the search box and leave search mode WITHOUT re-rendering; callers
// (openSettings, nav click) render the panel they want right after.
function _resetSettingsSearchInput() {
  const input = _settingsSearchInput();
  if (input) input.value = '';
  _settingsSearchQuery = '';
  const modal = document.getElementById('settings-modal');
  if (modal) modal.classList.remove('settings-searching');
}

// Clear the search and restore the normal view of the active panel.
function clearSettingsSearch() {
  _resetSettingsSearchInput();
  selectSettingsTab(state.activeSettingsTab);
}

// Render a panel's static template into a detached, translated container.
// The templates are the same trusted static strings renderSettingsPanel
// injects; nothing user-controlled reaches this innerHTML.
function _panelFragment(tab) {
  const html = SETTINGS_PANELS[tab];
  if (typeof html !== 'string') return null;
  const box = document.createElement('div');
  box.innerHTML = html;
  translateDOMTree(box);
  return box;
}

function _rowGroupHeadingText(row) {
  let prev = row.previousElementSibling;
  while (prev) {
    if (prev.classList.contains('settings-group-heading')) return prev.textContent || '';
    prev = prev.previousElementSibling;
  }
  return '';
}

function _rowMatches(row, tokens) {
  const label = row.querySelector('.settings-item-label');
  const descs = row.querySelectorAll('.settings-item-desc');
  let text = label ? label.textContent : '';
  descs.forEach(d => { text += ' ' + d.textContent; });
  const heading = _rowGroupHeadingText(row);
  if (heading) text += ' ' + heading;
  text = text.toLowerCase();
  return tokens.every(t => text.includes(t));
}

// Render the cross-panel results for `query` into #settings-content.
function renderSettingsSearch(query) {
  const content = document.getElementById('settings-content');
  if (!content) return;
  _settingsSearchQuery = String(query || '').trim();
  if (!_settingsSearchQuery) { clearSettingsSearch(); return; }
  if (typeof _cancelHotkeyCapture === 'function') _cancelHotkeyCapture();
  document.getElementById('settings-modal')?.classList.add('settings-searching');

  const tokens = _settingsSearchQuery.toLowerCase().split(/\s+/).filter(Boolean);
  const isMac = document.body.classList.contains('platform-mac');
  content.innerHTML = '';
  let total = 0;

  document.querySelectorAll('.settings-nav-item[data-tab]').forEach(nav => {
    // A tab this build does not show (sync without the feature) is not
    // searched either.
    if (nav.classList.contains('hidden')) return;
    const tab = nav.dataset.tab;
    const title = nav.textContent.trim();
    const box = _panelFragment(tab);
    const rows = box
      ? [...box.querySelectorAll('.settings-item')].filter(
          r => (!isMac || !r.classList.contains('platform-non-mac-only')) && _rowMatches(r, tokens)
        )
      : [];
    const titleHit = tokens.every(t => title.toLowerCase().includes(t));
    if (!rows.length && !titleHit) return;

    const group = document.createElement('section');
    group.className = 'settings-search-group';
    const heading = document.createElement('button');
    heading.type = 'button';
    heading.className = 'settings-search-heading settings-search-result';
    heading.dataset.searchTab = tab;
    heading.tabIndex = -1;
    heading.textContent = title; // textContent: never parsed as HTML
    group.appendChild(heading);
    total++;

    const live = _LIVE_SEARCH_PANELS.has(tab);
    for (const row of rows) {
      row.classList.add('settings-search-result');
      row.dataset.searchTab = tab;
      row.tabIndex = -1;
      if (!live) {
        const ctrl = row.querySelector('.settings-item-control');
        if (ctrl) {
          ctrl.innerHTML = '';
          const jump = document.createElement('button');
          jump.type = 'button';
          jump.className = 'settings-btn settings-search-jump';
          jump.textContent = I18n.t('settings.search_go_to');
          ctrl.appendChild(jump);
        }
      }
      group.appendChild(row);
      total++;
    }
    content.appendChild(group);
  });

  if (!total) {
    const empty = document.createElement('div');
    empty.className = 'empty-state settings-search-empty';
    empty.textContent = I18n.t('settings.search_no_results', { query: _settingsSearchQuery });
    content.appendChild(empty);
    return;
  }

  // Reflect stored values into the live rows, then run the async populators
  // the moved rows depend on (each guards on its element being present).
  _applySettingsToPanel();
  // A row hidden by a sibling-dependent rule (attachment subfolder) still
  // matched the query, so show it here.
  content.querySelectorAll('.settings-item').forEach(r => { r.style.display = ''; });
  if (document.getElementById('font-family-select')) _populateFontFamilySelect();
  if (document.getElementById('setting-theme-select') && typeof _initThemesControl === 'function') _initThemesControl();
  if (document.getElementById('css-snippets-list') && typeof _initSnippetsControl === 'function') _initSnippetsControl();
  if (document.getElementById('file-recovery-interval') && typeof _initFileRecoverySettings === 'function') _initFileRecoverySettings();
  if (content.querySelector('[id^="periodic-"][id$="-template"]') && typeof _populatePeriodicTemplateSelects === 'function') {
    _populatePeriodicTemplateSelects(state.vaultConfig);
  }
  if (content.querySelector('input[data-plugin-id]') && typeof _initCorePluginsPanel === 'function') _initCorePluginsPanel();
}

// Leave search mode and show `el`'s setting in its own panel, scrolled into
// view and briefly highlighted. Rows are matched by their label id, which is
// unique per setting.
function _jumpToSearchResult(el) {
  const tab = el.dataset.searchTab;
  const labelId = el.querySelector('.settings-item-label[id]')?.id;
  _resetSettingsSearchInput();
  selectSettingsTab(tab);
  const nav = document.querySelector(`.settings-nav-item[data-tab="${CSS.escape(tab)}"]`);
  const label = labelId ? document.getElementById(labelId) : null;
  const row = label ? label.closest('.settings-item') : null;
  if (row) {
    row.scrollIntoView({ block: 'center' });
    row.classList.add('settings-item--flash');
    setTimeout(() => row.classList.remove('settings-item--flash'), 1500);
    row.tabIndex = -1;
    row.focus();
  } else if (nav) {
    nav.focus();
  }
}

function _searchResults() {
  return [...document.querySelectorAll('#settings-content .settings-search-result')];
}

function _visibleNavItems() {
  return [...document.querySelectorAll('.settings-nav-item[data-tab]')].filter(b => b.offsetParent !== null);
}

// Returns true when the event was consumed.
function _handleSettingsArrow(e) {
  const active = document.activeElement;
  const down = e.key === 'ArrowDown';
  const input = _settingsSearchInput();

  if (active && active.classList.contains('settings-nav-item')) {
    const items = _visibleNavItems();
    const i = items.indexOf(active);
    const next = items[down ? Math.min(i + 1, items.length - 1) : Math.max(i - 1, 0)];
    if (next && next !== active) {
      if (isSettingsSearchActive()) _resetSettingsSearchInput();
      selectSettingsTab(next.dataset.tab);
      next.focus();
    } else if (!down && input) {
      input.focus();
    }
    return true;
  }

  if (active === input) {
    if (!down) return false; // let the caret move
    const results = _searchResults();
    const target = isSettingsSearchActive()
      ? results[0]
      : document.querySelector('.settings-nav-item.active') || _visibleNavItems()[0];
    if (target) target.focus();
    return !!target;
  }

  if (active && active.classList.contains('settings-search-result')) {
    const results = _searchResults();
    const i = results.indexOf(active);
    if (down) {
      if (i < results.length - 1) results[i + 1].focus();
    } else if (i > 0) {
      results[i - 1].focus();
    } else if (input) {
      input.focus();
    }
    return true;
  }
  return false;
}

// Capture-phase keydown for the open settings modal. Runs before the global
// handler in events.js; only stops propagation for keys it fully owns.
function _onSettingsKeydown(e) {
  if (!state.settingsOpen) return;
  // A hotkey rebind capture (settings_ui_hotkeys.js) owns every key, Escape
  // included; its own capture listener is registered after this one.
  if (typeof _hotkeyCaptureCancel !== 'undefined' && _hotkeyCaptureCancel) return;
  const input = _settingsSearchInput();
  const mod = e.metaKey || e.ctrlKey;

  if (mod && !e.altKey && !e.shiftKey && e.key.toLowerCase() === 'f') {
    if (!input) return;
    e.preventDefault();
    e.stopPropagation();
    input.focus();
    input.select();
    return;
  }

  if (e.key === 'Escape') {
    if (input && input.value !== '') {
      // First Escape clears the search; the modal stays open.
      e.preventDefault();
      e.stopPropagation();
      clearSettingsSearch();
      input.focus();
    }
    // Empty search: fall through to events.js, which closes settings.
    return;
  }

  if (mod || e.altKey) return;

  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    if (_handleSettingsArrow(e)) {
      e.preventDefault();
      e.stopPropagation();
    }
    return;
  }

  if (e.key === 'Enter') {
    const active = document.activeElement;
    let target = null;
    if (active && active.classList.contains('settings-search-result')) target = active;
    else if (active === input && isSettingsSearchActive()) target = _searchResults()[0] || null;
    if (target) {
      e.preventDefault();
      e.stopPropagation();
      _jumpToSearchResult(target);
    }
  }
}

function bindSettingsSearch() {
  if (_settingsSearchBound) return;
  _settingsSearchBound = true;
  const input = _settingsSearchInput();
  if (input) {
    input.addEventListener('input', () => renderSettingsSearch(input.value));
  }
  // Clicking a result heading or a read-only row's "Show" button jumps to it.
  const content = document.getElementById('settings-content');
  if (content) {
    content.addEventListener('click', e => {
      if (!isSettingsSearchActive()) return;
      const hit = e.target.closest('.settings-search-heading, .settings-search-jump');
      if (!hit) return;
      const el = hit.classList.contains('settings-search-heading') ? hit : hit.closest('.settings-search-result');
      if (el) _jumpToSearchResult(el);
    });
  }
  document.addEventListener('keydown', _onSettingsKeydown, true);
}
