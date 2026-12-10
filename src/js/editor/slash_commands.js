/* ═══════════════════════════════════════════════════════
   JASPER EDITOR — slash_commands.js
   Obsidian-parity Slash Commands core plugin:
   triggers on /(^|\s)\/([^\s\/]*)$/ during user edits, ranks
   commands with fuzzy highlighting + MRU recency, navigates via
   keyboard/mouse, deletes the /query span, and executes the command.
   ═══════════════════════════════════════════════════════ */

'use strict';

const SLASH_TRIGGER_RE = /(^|\s)\/([^\s\/]*)$/;
const SLASH_COMMAND_LIMIT = 100;

let _slashState = null;
let _popoverEl = null;
let _listEl = null;
let _resizeBound = false;

function isSlashCommandsEnabled() {
  return !!(typeof state !== 'undefined' && state && state.corePluginStates && state.corePluginStates['slash-commands']);
}

function isSlashCommandsOpen() {
  return Boolean(_slashState && _popoverEl && _popoverEl.isConnected);
}

function syncSlashCommandsUi() {
  if (!isSlashCommandsEnabled()) closeSlashCommands();
}

function matchSlashTrigger(lineText, cursorCol) {
  const prefix = String(lineText || '').slice(0, Math.max(0, cursorCol | 0));
  const m = prefix.match(SLASH_TRIGGER_RE);
  if (!m) return null;
  const startCol = m.index + m[1].length;
  return { startCol, endCol: cursorCol, query: m[2] };
}

function getSlashCommandSuggestions(query) {
  const cmds = typeof getAvailableCommands === 'function'
    ? getAvailableCommands({ includeUnimplemented: false })
    : [];
  const recent = typeof getRecentCommandIds === 'function' ? getRecentCommandIds() : [];
  const recentRank = new Map(recent.map((id, i) => [id, i]));
  const rankOf = id => (recentRank.has(id) ? recentRank.get(id) : Infinity);

  if (!query) {
    return cmds
      .slice()
      .sort((a, b) => rankOf(a.id) - rankOf(b.id) || a.label.localeCompare(b.label))
      .slice(0, SLASH_COMMAND_LIMIT)
      .map(item => ({ item, match: { score: 0, matches: [] } }));
  }

  const scored = [];
  for (const item of cmds) {
    const match = typeof fuzzyMatchWithRanges === 'function'
      ? fuzzyMatchWithRanges(query, item.label)
      : null;
    if (match) scored.push({ item, match });
  }
  scored.sort((a, b) =>
    b.match.score - a.match.score
    || rankOf(a.item.id) - rankOf(b.item.id)
    || a.item.label.localeCompare(b.item.label)
  );
  return scored.slice(0, SLASH_COMMAND_LIMIT);
}

function _onSlashWindowResize() {
  if (isSlashCommandsOpen()) _positionPopover();
}

function _ensurePopover() {
  if (_popoverEl) return _popoverEl;
  const el = document.createElement('div');
  el.className = 'suggestion-container slash-command-suggest';
  el.setAttribute('role', 'listbox');
  const list = document.createElement('div');
  list.className = 'suggestion';
  el.appendChild(list);

  // Prevent clicking a suggestion item from blurring the CM6 editor before click runs.
  el.addEventListener('mousedown', e => e.preventDefault());
  list.addEventListener('mousemove', e => {
    const row = e.target.closest('.suggestion-item');
    if (!row || !_slashState) return;
    const idx = Number(row.dataset.index);
    if (Number.isInteger(idx) && idx !== _slashState.selectedIndex) {
      _setSelected(idx, false);
    }
  });
  list.addEventListener('click', e => {
    const row = e.target.closest('.suggestion-item');
    if (!row || !_slashState) return;
    e.preventDefault();
    const idx = Number(row.dataset.index);
    if (Number.isInteger(idx)) _executeSelected(idx);
  });

  _popoverEl = el;
  _listEl = list;
  return _popoverEl;
}

function _renderTitleHtml(label, matches) {
  const hi = typeof highlightRangesHtml === 'function'
    ? highlightRangesHtml
    : (txt) => _escapeHtml(txt);
  const colonIdx = label.indexOf(': ');
  if (colonIdx !== -1) {
    const prefix = label.slice(0, colonIdx);
    const rest = label.slice(colonIdx + 2);
    return `<span class="suggestion-prefix">${hi(prefix, matches, 0)}</span><span>${hi(rest, matches, -(colonIdx + 2))}</span>`;
  }
  return `<span>${hi(label, matches, 0)}</span>`;
}

function _renderItems() {
  if (!_slashState || !_listEl || !_popoverEl) return;
  const label = typeof I18n !== 'undefined' && typeof I18n.t === 'function'
    ? I18n.t('slash_commands.listbox_label')
    : 'Slash commands';
  _popoverEl.setAttribute('aria-label', label && label !== 'slash_commands.listbox_label' ? label : 'Slash commands');

  const sel = _slashState.selectedIndex;
  _listEl.innerHTML = _slashState.items.map(({ item, match }, i) => {
    const hotkeys = typeof getCommandHotkeys === 'function' ? getCommandHotkeys(item) : [];
    const auxHtml = hotkeys.length
      ? `<div class="suggestion-aux">${hotkeys.map(k => `<kbd class="suggestion-hotkey">${_escapeHtml(k)}</kbd>`).join('')}</div>`
      : '';
    const titleHtml = _renderTitleHtml(item.label, match.matches);
    const selected = i === sel;
    return `<div class="suggestion-item mod-complex${selected ? ' is-selected' : ''}" role="option" id="slash-opt-${i}" aria-selected="${selected}" data-index="${i}"><div class="suggestion-content"><div class="suggestion-title">${titleHtml}</div></div>${auxHtml}</div>`;
  }).join('');
  _popoverEl.setAttribute('aria-activedescendant', `slash-opt-${sel}`);
}

function _setSelected(idx, shouldScroll) {
  if (!_slashState || !_listEl || !_popoverEl) return;
  const len = _slashState.items.length;
  if (!len) return;
  const next = ((idx % len) + len) % len;
  const prev = _slashState.selectedIndex;
  const rows = _listEl.children;
  if (rows[prev]) {
    rows[prev].classList.remove('is-selected');
    rows[prev].setAttribute('aria-selected', 'false');
  }
  _slashState.selectedIndex = next;
  const row = rows[next];
  if (row) {
    row.classList.add('is-selected');
    row.setAttribute('aria-selected', 'true');
    if (shouldScroll && typeof row.scrollIntoView === 'function') {
      row.scrollIntoView({ block: 'nearest' });
    }
  }
  _popoverEl.setAttribute('aria-activedescendant', `slash-opt-${next}`);
}

function _pageStep(direction) {
  if (!_slashState || !_listEl) return;
  const len = _slashState.items.length;
  if (!len) return;
  const row = _listEl.children[_slashState.selectedIndex];
  const rowH = row && row.clientHeight ? row.clientHeight : 28;
  const visible = Math.max(1, Math.floor((_listEl.clientHeight || 280) / rowH));
  const next = direction > 0
    ? Math.min(len - 1, _slashState.selectedIndex + visible)
    : Math.max(0, _slashState.selectedIndex - visible);
  _setSelected(next, true);
}

function _positionPopover() {
  if (!_slashState || !_popoverEl) return;
  const { view, from, to } = _slashState;
  const startCoords = view.coordsAtPos(from);
  const endCoords = view.coordsAtPos(to);
  if (!startCoords || !endCoords) {
    closeSlashCommands();
    return;
  }

  const scroller = view.scrollDOM;
  if (scroller) {
    const sr = scroller.getBoundingClientRect();
    if (startCoords.bottom < sr.top - 4 || startCoords.top > sr.bottom + 4) {
      closeSlashCommands();
      return;
    }
  }

  const rect = _popoverEl.getBoundingClientRect();
  const w = rect.width || 320;
  const h = rect.height || 240;
  const gap = 5;
  const pad = 8;

  const anchorTop = Math.min(startCoords.top, endCoords.top);
  const anchorBottom = Math.max(startCoords.bottom, endCoords.bottom);
  let top = anchorBottom + gap;
  const belowFits = top + h <= window.innerHeight - pad;
  const aboveTop = anchorTop - h - gap;
  if (!belowFits && (aboveTop >= pad || anchorTop > window.innerHeight - anchorBottom)) {
    top = aboveTop;
  }
  top = Math.max(pad, Math.min(top, Math.max(pad, window.innerHeight - h - pad)));

  const isRtl = getComputedStyle(document.documentElement).direction === 'rtl'
    || getComputedStyle(_popoverEl).direction === 'rtl';
  let left = isRtl
    ? Math.max(startCoords.right, endCoords.right) - w
    : Math.min(startCoords.left, endCoords.left);
  left = Math.max(pad, Math.min(left, Math.max(pad, window.innerWidth - w - pad)));

  _popoverEl.style.position = 'fixed';
  _popoverEl.style.left = `${Math.round(left)}px`;
  _popoverEl.style.top = `${Math.round(top)}px`;
}

function closeSlashCommands() {
  _slashState = null;
  if (_popoverEl) {
    _popoverEl.removeAttribute('aria-activedescendant');
    if (_popoverEl.parentNode) _popoverEl.parentNode.removeChild(_popoverEl);
  }
  if (_listEl) _listEl.innerHTML = '';
  if (_resizeBound) {
    window.removeEventListener('resize', _onSlashWindowResize);
    _resizeBound = false;
  }
}

function _executeSelected(idx) {
  if (!_slashState) return;
  const { leafId, view, from, to, items } = _slashState;
  const entry = items[idx];
  const cmd = entry && entry.item;

  // Close first so command execution (e.g. toggling reading view) sees clean state.
  closeSlashCommands();

  if (!cmd || !view || !view.dom || !view.dom.isConnected) return;
  if (typeof state !== 'undefined' && state && state.workspace && leafId) {
    state.workspace.activeLeafId = leafId;
  }

  const safeFrom = Math.max(0, Math.min(from, view.state.doc.length));
  const safeTo = Math.max(safeFrom, Math.min(to, view.state.doc.length));
  view.dispatch({
    changes: { from: safeFrom, to: safeTo, insert: '' },
    selection: { anchor: safeFrom },
  });
  view.focus();

  if (typeof recordRecentCommand === 'function') recordRecentCommand(cmd.id);

  if (window.__pluginApp?.commands?._map?.[cmd.id]) {
    window.__pluginApp.commands.executeCommandById(cmd.id);
    return;
  }
  const pluginCmd = window._pluginCommands instanceof Map ? window._pluginCommands.get(cmd.id) : null;
  if (pluginCmd) {
    try {
      if (typeof pluginCmd.checkCallback === 'function') pluginCmd.checkCallback(false);
      else if (typeof pluginCmd.callback === 'function') pluginCmd.callback();
    } catch (err) {
      console.error('[slash-commands] plugin command threw', err);
    }
    return;
  }
  if (typeof handleAction === 'function') {
    handleAction(cmd.id, null);
  }
}

function createSlashSuggestHooks(leafId) {
  return {
    isOpen(view) {
      return Boolean(_slashState && _slashState.view === view && _popoverEl && _popoverEl.isConnected);
    },
    onUpdate(view, info) {
      const owned = Boolean(_slashState && _slashState.view === view);
      if (!isSlashCommandsEnabled() || !view.hasFocus || info.inCode) {
        if (owned) closeSlashCommands();
        return;
      }
      const sel = view.state.selection.main;
      if (!sel.empty) {
        if (owned) closeSlashCommands();
        return;
      }
      const line = view.state.doc.lineAt(sel.head);
      const col = sel.head - line.from;
      const hit = matchSlashTrigger(line.text, col);
      if (!hit) {
        if (owned) closeSlashCommands();
        return;
      }
      // Only open initially on user text edits (not cursor movement or setDoc).
      if (!owned && !info.userEdit) return;

      const items = getSlashCommandSuggestions(hit.query);
      if (!items.length) {
        if (owned) closeSlashCommands();
        return;
      }

      const prevSelectedId = owned && _slashState.items[_slashState.selectedIndex]?.item?.id;
      const preservedIdx = prevSelectedId && _slashState.query === hit.query
        ? Math.max(0, items.findIndex(e => e.item.id === prevSelectedId))
        : 0;

      _slashState = {
        leafId,
        view,
        from: line.from + hit.startCol,
        to: line.from + hit.endCol,
        query: hit.query,
        items,
        selectedIndex: preservedIdx,
      };
      const el = _ensurePopover();
      if (!el.isConnected) document.body.appendChild(el);
      if (!_resizeBound) {
        window.addEventListener('resize', _onSlashWindowResize, { passive: true });
        _resizeBound = true;
      }
      _renderItems();
      _positionPopover();
    },
    onKey(key, view) {
      if (!_slashState || _slashState.view !== view) return false;
      switch (key) {
        case 'ArrowDown':
        case 'Ctrl-n':
          _setSelected(_slashState.selectedIndex + 1, true);
          return true;
        case 'ArrowUp':
        case 'Ctrl-p':
          _setSelected(_slashState.selectedIndex - 1, true);
          return true;
        case 'Home':
          _setSelected(0, true);
          return true;
        case 'End':
          _setSelected(_slashState.items.length - 1, true);
          return true;
        case 'PageDown':
          _pageStep(1);
          return true;
        case 'PageUp':
          _pageStep(-1);
          return true;
        case 'Enter':
        case 'Tab':
          _executeSelected(_slashState.selectedIndex);
          return true;
        case 'Escape':
          closeSlashCommands();
          return true;
        default:
          return false;
      }
    },
    onScroll(view) {
      if (_slashState && _slashState.view === view) _positionPopover();
    },
    onBlur(view) {
      if (_slashState && _slashState.view === view) closeSlashCommands();
    },
    onDestroy(view) {
      if (_slashState && _slashState.view === view) closeSlashCommands();
    },
  };
}
