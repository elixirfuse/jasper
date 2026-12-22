/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_switcher.js
   Quick switcher and command palette.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Quick Switcher ────────────────────────────────────────
// Optional `pickMode` ({filter, onPick}) repurposes the switcher as a
// generic vault-file picker (used by canvas.js's canvas-add-from-note /
// canvas-add-media handlers) instead of its default "open in editor"
// behavior — additive, so the plain Ctrl+O flow (no argument) is unchanged.
let _qsPickMode = null;
let _qsBound = false;

function _ensureQsInstructionFooter() {
  const box = document.querySelector('#quick-switcher-modal .quick-switcher');
  if (!box) return null;
  let el = document.getElementById('qs-instructions');
  if (!el) {
    el = document.createElement('div');
    el.id = 'qs-instructions';
    el.className = 'qs-instructions hidden';
    box.appendChild(el);
  }
  return el;
}

// ArrowDown / ArrowUp over a non-empty result list: moves `.selected`,
// wrapping at both ends.
function _moveResultSelection(items, key) {
  let idx = items.findIndex(el => el.classList.contains('selected'));
  if (idx < 0) idx = 0;
  else idx = (idx + (key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
  items.forEach((el, i) => {
    const sel = i === idx;
    el.classList.toggle('selected', sel);
    el.setAttribute('aria-selected', String(sel));
  });
  items[idx].scrollIntoView?.({ block: 'nearest' });
}

function _bindQuickSwitcherKeys() {
  if (_qsBound) return;
  const input = $('qs-input');
  if (!input || typeof input.addEventListener !== 'function') return;
  _qsBound = true;
  input.addEventListener('keydown', e => {
    // Keys that drive an IME composition (candidate list, commit) are not ours.
    if (e.isComposing || e.keyCode === 229) return;
    const results = $('qs-results');
    if (!results) return;
    const items = Array.from(results.querySelectorAll('.qs-item:not(.qs-empty)'));
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      if (!items.length) return;
      e.preventDefault();
      _moveResultSelection(items, e.key);
      return;
    }
    if (e.key === 'Enter') {
      e.preventDefault();
      // Closing the switcher gives the focus back before this event reaches
      // document, whose Enter handler would then click a focused tree row.
      e.stopPropagation();
      const pickMode = _qsPickMode;
      const modKey = !!(e.metaKey || e.ctrlKey);
      const shiftKey = !!e.shiftKey;
      const query = input.value.trim();
      const selected = results.querySelector('.qs-item.selected:not(.qs-empty)') || items[0] || null;
      if (pickMode && typeof pickMode.onPick === 'function') {
        let picked = null;
        if (selected && !(pickMode.allowCreate && modKey)) {
          picked = { name: selected.dataset.file, rel_path: selected.dataset.path || undefined };
        }
        if (picked || (pickMode.allowCreate && query)) {
          const cb = pickMode.onPick;
          closeQuickSwitcher();
          cb(picked, { shiftKey, modKey, query });
        }
        return;
      }
      if (selected) selected.click();
    }
  });
}

// ── Fuzzy matching helpers ────────────────────────────────
// Folding (accents + transliteration) comes from core/text_fold.js's
// foldText / foldTextWithMap, shared with vault search highlighting and the
// file-tree filter.

const RECENT_COMMANDS_KEY = 'jasper.recent-commands';
const RECENT_COMMANDS_MAX = 100;

function getRecentCommandIds() {
  try {
    const raw = localStorage.getItem(RECENT_COMMANDS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed.filter(id => typeof id === 'string' && id) : [];
  } catch (_) {
    return [];
  }
}

function recordRecentCommand(cmdId) {
  if (!cmdId) return;
  try {
    const next = [cmdId, ...getRecentCommandIds().filter(id => id !== cmdId)].slice(0, RECENT_COMMANDS_MAX);
    localStorage.setItem(RECENT_COMMANDS_KEY, JSON.stringify(next));
  } catch (_) {}
}

// Merge contiguous or overlapping [start, end) ranges in-place.
function _mergeMatchRanges(raw) {
  if (!raw.length) return raw;
  const out = [raw[0].slice()];
  for (let i = 1; i < raw.length; i++) {
    const last = out[out.length - 1];
    if (raw[i][0] <= last[1]) last[1] = Math.max(last[1], raw[i][1]);
    else out.push(raw[i].slice());
  }
  return out;
}

// Fuzzy match returning `{ score, matches: [[start, end], ...] }` mapped back
// to original-text offsets, or `null` when unmatched.
function fuzzyMatchWithRanges(query, text) {
  const rawQuery = String(query == null ? '' : query).trim();
  if (!rawQuery) return { score: 0, matches: [] };
  const str = String(text == null ? '' : text);
  const q = foldText(rawQuery).replace(/\s+/g, '');
  if (!q) return { score: 0, matches: [] };
  const { text: t, starts, ends } = foldTextWithMap(str);

  const sub = t.indexOf(q);
  if (sub >= 0) {
    const boundary = sub === 0 || /[^a-z0-9]/.test(t[sub - 1]);
    const score = 1000 + (boundary ? 200 : 0) - sub - (t.length - q.length) * 0.1;
    const start = starts[sub];
    const end = ends[sub + q.length - 1];
    return { score, matches: start < end ? [[start, end]] : [] };
  }

  let score = 0, ti = 0, run = 0;
  const rawRanges = [];
  for (const qc of q) {
    const found = t.indexOf(qc, ti);
    if (found < 0) return null;
    run = found === ti ? run + 1 : 0;
    const boundary = found === 0 || /[^a-z0-9]/.test(t[found - 1]);
    score += 1 + run * 5 + (boundary ? 8 : 0) - (found - ti) * 0.2;
    rawRanges.push([starts[found], ends[found]]);
    ti = found + 1;
  }
  return { score, matches: _mergeMatchRanges(rawRanges) };
}

// Render `text` with `[start, end)` `matches` (shifted by `offset`) wrapped in
// `<span class="suggestion-highlight">…</span>`. Every segment is escaped.
function highlightRangesHtml(text, matches, offset = 0) {
  const str = String(text == null ? '' : text);
  if (!matches || !matches.length) return _escapeHtml(str);
  let out = '', pos = 0;
  for (let i = 0; i < matches.length && pos < str.length; i++) {
    let s = matches[i][0] + offset;
    const e = matches[i][1] + offset;
    if (e <= 0) continue;
    if (s >= str.length) break;
    if (s < pos) s = pos;
    if (s > pos) out += _escapeHtml(str.slice(pos, s));
    const end = Math.min(e, str.length);
    if (end > s) {
      out += '<span class="suggestion-highlight">' + _escapeHtml(str.slice(s, end)) + '</span>';
      pos = end;
    }
  }
  if (pos < str.length) out += _escapeHtml(str.slice(pos));
  return out;
}

// Subsequence fuzzy score: -1 = no match. Higher is better. Rewards a
// substring hit, consecutive runs, and matches at word starts.
function _fuzzyScore(query, text) {
  return _fuzzyScoreFolded(_foldQuery(query), foldText(text));
}

// Folded query with whitespace removed (what _fuzzyScoreFolded expects).
function _foldQuery(query) {
  return foldText(query).replace(/\s+/g, '');
}

// Same score over already-folded inputs, so callers fold the query once per
// keystroke and each candidate once per vault load, not once per comparison.
function _fuzzyScoreFolded(q, t) {
  if (!q) return 0;
  const sub = t.indexOf(q);
  if (sub >= 0) {
    const boundary = sub === 0 || /[^a-z0-9]/.test(t[sub - 1]);
    return 1000 + (boundary ? 200 : 0) - sub - (t.length - q.length) * 0.1;
  }
  let score = 0, ti = 0, run = 0;
  for (const qc of q) {
    const found = t.indexOf(qc, ti);
    if (found < 0) return -1;
    run = found === ti ? run + 1 : 0;
    const boundary = found === 0 || /[^a-z0-9]/.test(t[found - 1]);
    score += 1 + run * 5 + (boundary ? 8 : 0) - (found - ti) * 0.2;
    ti = found + 1;
  }
  return score;
}

// Filter + rank `items` by fuzzy score on `getText(item)`; stable on ties.
// Optional `getFolded(item)` returns the pre-folded text (cached by the
// caller) so foldText isn't re-run per item per keystroke.
function _fuzzyFilter(items, query, getText, getFolded) {
  if (!query) return items;
  const q = _foldQuery(query);
  const folded = getFolded || (item => foldText(getText(item)));
  return items
    .map((item, i) => ({ item, i, score: _fuzzyScoreFolded(q, folded(item)) }))
    .filter(r => r.score >= 0)
    .sort((a, b) => b.score - a.score || a.i - b.i)
    .map(r => r.item);
}

// Rendered rows are capped: building and highlighting thousands of rows per
// keystroke in a large vault is the cost; nobody scrolls past the top 200.
const QS_MAX_RESULTS = 200;

// VAULT item -> { name, folded } for the switcher's match text. Keyed by the
// item object, so a vault tree reload (which replaces VAULT with fresh
// objects) invalidates it implicitly; the stored name guards an in-place
// rename of a kept object.
let _qsFoldCache = new WeakMap();

function _qsFoldedName(f) {
  const hit = _qsFoldCache.get(f);
  if (hit && hit.name === f.name) return hit.folded;
  const folded = foldText(f.name.replace(/\.(md|canvas)$/, ''));
  _qsFoldCache.set(f, { name: f.name, folded });
  return folded;
}

function openQuickSwitcher(pickMode) {
  _qsPickMode = pickMode || null;
  _bindQuickSwitcherKeys();
  $('quick-switcher-modal').classList.remove('hidden');
  const input = $('qs-input');
  if (pickMode && pickMode.placeholder) {
    input.dataset.origPlaceholder = input.dataset.origPlaceholder || input.placeholder || '';
    input.placeholder = pickMode.placeholder;
  }
  input.value = (pickMode && typeof pickMode.initialValue === 'string') ? pickMode.initialValue : '';
  const instrEl = _ensureQsInstructionFooter();
  if (instrEl) {
    const list = pickMode && Array.isArray(pickMode.instructions) ? pickMode.instructions : [];
    if (list.length) {
      instrEl.innerHTML = list.map(it =>
        `<span class="qs-instruction"><kbd>${_escapeHtml(it.key)}</kbd> ${_escapeHtml(it.label)}</span>`
      ).join('');
      instrEl.classList.remove('hidden');
    } else {
      instrEl.innerHTML = '';
      instrEl.classList.add('hidden');
    }
  }
  renderQuickSwitcherResults(input.value);
  setTimeout(() => input.focus(), 50);
}

function closeQuickSwitcher() {
  $('quick-switcher-modal').classList.add('hidden');
  const input = $('qs-input');
  if (input && input.dataset.origPlaceholder != null) {
    input.placeholder = input.dataset.origPlaceholder;
    delete input.dataset.origPlaceholder;
  }
  const instrEl = $('qs-instructions');
  if (instrEl) {
    instrEl.innerHTML = '';
    instrEl.classList.add('hidden');
  }
  _qsPickMode = null;
}

function renderQuickSwitcherResults(query) {
  const results = $('qs-results');
  results.setAttribute('role', 'listbox');
  results.scrollTop = 0; // the first result is selected again, so show it
  const pickMode = _qsPickMode;
  // Quick switcher option "Show attachments" (on unless switched off).
  const notesOnly = !pickMode && state.vaultConfig?.quick_switcher_show_attachments === false;
  const allFiles = VAULT.filter(f => f.type === 'file' && (!notesOnly || /\.(md|canvas|base)$/i.test(f.name)));
  const files = pickMode && typeof pickMode.filter === 'function'
    ? allFiles.filter(pickMode.filter)
    : allFiles;
  const filtered = (query
    ? _fuzzyFilter(files, query, f => f.name.replace(/\.(md|canvas)$/, ''), _qsFoldedName)
    : files).slice(0, QS_MAX_RESULTS);

  if (!filtered.length) {
    if (pickMode && pickMode.allowCreate && query.trim()) {
      const q = query.trim();
      const createMsg = I18n.t('note_composer.create_note_item', { name: q });
      results.innerHTML = `<div class="qs-item selected qs-create" role="option" aria-selected="true" data-create="${_escapeHtml(q)}"><span>${_escapeHtml(createMsg)}</span></div>`;
      results.querySelector('.qs-create')?.addEventListener('click', () => {
        const cb = pickMode.onPick;
        closeQuickSwitcher();
        if (typeof cb === 'function') cb(null, { shiftKey: false, modKey: true, query: q });
      });
      return;
    }
    results.innerHTML = `<div class="qs-item qs-empty" data-i18n-text="generic.no_matching">${I18n.t("generic.no_matching")}</div>`;
    return;
  }

  results.innerHTML = filtered.map((f, i) => {
    const name = f.name.replace('.md','').replace('.canvas','');
    const rel = f.rel_path || '';
    const slash = rel.lastIndexOf('/');
    const dir = slash > 0 ? rel.slice(0, slash) : '';
    const icon = f.name.endsWith('.canvas')
      ? `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
      : `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
    return `<div class="qs-item${i === 0 ? ' selected' : ''}" role="option" aria-selected="${i === 0 ? 'true' : 'false'}" data-file="${_escapeHtml(f.name)}" data-path="${_escapeHtml(rel)}">${icon}<span>${query ? highlightFoldedHtml(name, query) : _escapeHtml(name)}</span>${dir ? `<span class="qs-item-path">${_escapeHtml(dir)}</span>` : ''}</div>`;
  }).join('');

  results.querySelectorAll('.qs-item').forEach(item => {
    item.addEventListener('click', () => {
      const fname = item.dataset.file;
      const path = item.dataset.path || undefined;
      if (pickMode && typeof pickMode.onPick === 'function') {
        const picked = filtered.find(f => f.name === fname && (f.rel_path || undefined) === path) || { name: fname, rel_path: path };
        const cb = pickMode.onPick;
        closeQuickSwitcher();
        cb(picked, { shiftKey: false, modKey: false, query: ($('qs-input')?.value || '').trim() });
        return;
      }
      const displayName = fname.replace('.md','').replace('.canvas','');
      // Pass rel_path so the tab is vault-backed (loads content, saves edits);
      // without it openFileInEditor creates a pathless shell.
      openFileInEditor(displayName, path);
      closeQuickSwitcher();
    });
  });
}

// ── Command Palette ───────────────────────────────────────
function openCommandPalette() {
  $('command-palette-modal').classList.remove('hidden');
  const input = $('cp-input');
  input.value = '';
  renderCommandResults('');
  setTimeout(() => input.focus(), 50);
}

function closeCommandPalette() {
  $('command-palette-modal').classList.add('hidden');
}

// Bound to #cp-input in core/events.js.
function onCommandPaletteKeydown(e) {
  if (e.isComposing || e.keyCode === 229) return; // IME composition
  const results = $('cp-results');
  if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    e.preventDefault();
    const items = Array.from(results.querySelectorAll('.cp-item:not(.cp-empty):not(.cp-item-unimplemented)'));
    if (items.length) _moveResultSelection(items, e.key);
    return;
  }
  if (e.key === 'Enter') {
    e.preventDefault();
    e.stopPropagation(); // same reason as in the quick switcher
    // Only what is highlighted runs: nothing is when the top result is unavailable.
    results.querySelector('.cp-item.selected')?.click();
  }
}

function _commandIcon(cmdId) {
  switch (cmdId) {
    case 'create-new-note':
    case 'new-tab':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="12" y1="18" x2="12" y2="12"/><line x1="9" y1="15" x2="15" y2="15"/></svg>`;
    case 'open-daily-note':
    case 'open-weekly-note':
    case 'open-monthly-note':
    case 'open-quarterly-note':
    case 'open-prev-periodic-note':
    case 'open-next-periodic-note':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="4" width="18" height="18" rx="2"/><line x1="16" y1="2" x2="16" y2="6"/><line x1="8" y1="2" x2="8" y2="6"/><line x1="3" y1="10" x2="21" y2="10"/></svg>`;
    case 'open-quick-switcher':
    case 'search-in-vault':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><circle cx="11" cy="11" r="8"/><line x1="21" y1="21" x2="16.65" y2="16.65"/></svg>`;
    case 'open-settings':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>`;
    case 'split-right':
    case 'split-down':
    case 'toggle-left-sidebar':
    case 'toggle-right-sidebar':
    case 'close-pane':
    case 'close-tab':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="4" width="18" height="16" rx="2"/><line x1="12" y1="4" x2="12" y2="20"/></svg>`;
    case 'toggle-reading-view':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z"/><path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"/></svg>`;
    case 'open-graph-view':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><circle cx="12" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/><line x1="12" y1="7" x2="5" y2="17"/><line x1="12" y1="7" x2="19" y2="17"/></svg>`;
    case 'create-canvas':
    case 'export-canvas-png':
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`;
    default:
      return `<svg aria-hidden="true" viewBox="0 0 24 24" width="14" height="14"><polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/></svg>`;
  }
}

// Resolve display hotkey chords for a command entry, honoring explicit unbinds.
function getCommandHotkeys(cmd) {
  if (!cmd) return [];
  const hasDefaults = typeof DEFAULT_HOTKEYS !== 'undefined' && DEFAULT_HOTKEYS;
  const isRegistryCommand = cmd.id && hasDefaults && Object.prototype.hasOwnProperty.call(DEFAULT_HOTKEYS, cmd.id);
  const liveChords = cmd.id && typeof state !== 'undefined' && state && state.hotkeys && state.hotkeys[cmd.id];
  if (liveChords && liveChords.length) {
    return typeof chordToDisplay === 'function' ? liveChords.map(chordToDisplay) : liveChords.slice();
  }
  if (isRegistryCommand) return [];
  return cmd.shortcut ? [cmd.shortcut] : [];
}

// Collect translated built-in, Publish, and live plugin commands.
function getAvailableCommands({ includeUnimplemented = false } = {}) {
  const pluginCmds = [];
  if (window._pluginCommands instanceof Map) {
    const cmds = window.__pluginApp?.commands;
    for (const c of window._pluginCommands.values()) {
      // Hide commands that can't run right now (checkCallback false) or at all
      // (editor-only callbacks without an Editor shim).
      let runnable;
      if (typeof cmds?.isCommandAvailable === 'function') {
        runnable = cmds.isCommandAvailable(c?.id);
      } else if (typeof c?.checkCallback === 'function') {
        try { runnable = !!c.checkCallback(true); } catch (_) { runnable = false; }
      } else {
        runnable = typeof c?.callback === 'function';
      }
      if (c && c.id && c.name && runnable) {
        pluginCmds.push({ id: c.id, label: c.name, shortcut: '' });
      }
    }
  }
  const publishCmds = (typeof isPublishEnabled === 'function' && isPublishEnabled()) ? [
    { id: 'publish-view-changes', label: I18n.t('commands.publish-view-changes'), shortcut: '' },
    { id: 'publish-current-file', label: I18n.t('commands.publish-current-file'), shortcut: '' },
    { id: 'publish-open-live', label: I18n.t('commands.publish-open-live'), shortcut: '' },
  ] : [];
  const corePluginCmds = [];
  if (typeof isNoteComposerEnabled === 'function' && isNoteComposerEnabled()) {
    corePluginCmds.push(
      { id: 'note-composer-merge-file', label: I18n.t('commands.note-composer-merge-file'), shortcut: '' },
      { id: 'note-composer-extract-selection', label: I18n.t('commands.note-composer-extract-selection'), shortcut: '' },
      { id: 'note-composer-extract-heading', label: I18n.t('commands.note-composer-extract-heading'), shortcut: '' },
    );
  }
  if (typeof isUniqueNoteEnabled === 'function' && isUniqueNoteEnabled()) {
    corePluginCmds.push(
      { id: 'unique-note-create', label: I18n.t('commands.unique-note-create'), shortcut: '' },
      { id: 'unique-note-insert-link', label: I18n.t('commands.unique-note-insert-link'), shortcut: '' },
    );
  }
  if (typeof isRandomNoteEnabled === 'function' && isRandomNoteEnabled()) {
    corePluginCmds.push(
      { id: 'random-note-open', label: I18n.t('commands.random-note-open'), shortcut: '' },
    );
  }
  if (typeof isWebViewerEnabled === 'function' && isWebViewerEnabled()) {
    corePluginCmds.push(
      { id: 'webviewer-open', label: I18n.t('commands.webviewer-open'), shortcut: '' },
      { id: 'webviewer-search', label: I18n.t('commands.webviewer-search'), shortcut: '' },
      { id: 'webviewer-toggle-reader', label: I18n.t('commands.webviewer-toggle-reader'), shortcut: '' },
      { id: 'webviewer-focus-address-bar', label: I18n.t('commands.webviewer-focus-address-bar'), shortcut: '' },
      { id: 'webviewer-save-to-vault', label: I18n.t('commands.webviewer-save-to-vault'), shortcut: '' },
      { id: 'webviewer-zoom-in', label: I18n.t('commands.webviewer-zoom-in'), shortcut: '' },
      { id: 'webviewer-zoom-reset', label: I18n.t('commands.webviewer-zoom-reset'), shortcut: '' },
      { id: 'webviewer-zoom-out', label: I18n.t('commands.webviewer-zoom-out'), shortcut: '' },
      { id: 'webviewer-open-history', label: I18n.t('commands.webviewer-open-history'), shortcut: '' },
    );
  }
  const base = (typeof COMMANDS !== 'undefined' && Array.isArray(COMMANDS) ? COMMANDS : []).map(c => {
    const translatedLabel = c.id ? I18n.t("commands." + c.id) : c.label;
    const label = (translatedLabel && translatedLabel !== "commands." + c.id) ? translatedLabel : c.label;
    return { ...c, label };
  });
  const all = base.concat(publishCmds, corePluginCmds, pluginCmds);
  return includeUnimplemented ? all : all.filter(c => !!c.id);
}

function renderCommandResults(query) {
  const results = $('cp-results');
  results.setAttribute('role', 'listbox');
  results.scrollTop = 0; // the first result is selected again, so show it
  const commandsWithTranslatedLabels = getAvailableCommands({ includeUnimplemented: true });

  const filtered = query
    ? _fuzzyFilter(commandsWithTranslatedLabels, query, c => c.label)
    : _pinnedFirst(commandsWithTranslatedLabels);

  if (!filtered.length) {
    results.innerHTML = `<div class="cp-item cp-empty" data-i18n-text="commands.no_matching">${I18n.t("commands.no_matching")}</div>`;
    return;
  }

  results.innerHTML = filtered.map((c, i) => {
    const unimpl = !c.id;
    const selected = i === 0 && !unimpl;
    const hotkeys = getCommandHotkeys(c);
    const shortcut = hotkeys.length ? _escapeHtml(hotkeys.join(' / ')) : '';
    const trailing = shortcut
      ? `<span class="cp-item-shortcut">${shortcut}</span>`
      : unimpl
        ? `<span class="cp-item-badge">not available</span>`
        : '';
    return `
    <div class="cp-item${selected ? ' selected' : ''}${unimpl ? ' cp-item-unimplemented' : ''}" role="option" aria-selected="${selected}" data-cmd-id="${c.id || ''}" data-cmd-label="${_escapeHtml(c.label)}">
      ${_commandIcon(c.id)}
      <span>${query ? highlightFoldedHtml(c.label, query) : _escapeHtml(c.label)}</span>
      ${trailing}
    </div>`;
  }).join('');

  results.querySelectorAll('.cp-item').forEach(item => {
    item.addEventListener('click', () => {
      const cmdId = item.dataset.cmdId;
      if (!cmdId) {
        // Unimplemented: the palette already labels these — do nothing on click.
        return;
      }
      recordRecentCommand(cmdId);
      closeCommandPalette();
      handleAction(cmdId, null);
    });
  });
}

// Command palette option "Pinned commands": listed first, in pin order.
function _pinnedCommandIds() {
  const raw = state.vaultConfig && state.vaultConfig.pinned_commands;
  return Array.isArray(raw) ? raw.filter(id => typeof id === 'string') : [];
}

function _pinnedFirst(commands) {
  const ids = _pinnedCommandIds();
  const rank = c => { const i = ids.indexOf(c.id); return i < 0 ? ids.length : i; };
  return commands.slice().sort((a, b) => rank(a) - rank(b));
}
