/* ═══════════════════════════════════════════════════════
   JASPER UI — external_conflict.js
   A note changed on disk while its tab holds unsaved text.
   Autosave used to warn and then overwrite the other version half a second
   later. The tab's saves are held instead (`tab._conflict`, checked in
   saveActiveTab / saveActiveCanvasTab) until the user picks a version.
   The watcher's news comes too late for a save already on its way (and never
   without a watcher), so every save also says what it expects to replace
   (`tab._diskText`, see api.writeFile) and lands here when it is refused.
   Entry points: noteExternalChange, mergeOwnWrite, hasHeldConflicts,
   dropExternalConflicts, syncVaultWatchState.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Vault path -> { path, tabs, el }. Holds the tab objects themselves, so the
// text is still here (and can still be kept) after the user closes the tab.
const _extConflicts = new Map();

function _conflictLeafOf(tab) {
  if (!state.workspace || !state.workspace.root) return null;
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .find(leaf => leaf && (leaf.tabs || []).includes(tab)) || null;
}

function _endConflict(c) {
  if (_extConflicts.get(c.path) === c) _extConflicts.delete(c.path);
  for (const t of c.tabs) if (t._conflict === c) delete t._conflict;
  if (c.el) c.el.remove();
}

// `tabs`: the dirty tabs of `path`. Holds first, then looks at the disk: a
// touched timestamp or a sync client's attributes also arrive as "modified".
async function noteExternalChange(path, tabs) {
  const open = _extConflicts.get(path);
  if (open) {
    for (const t of tabs) if (!open.tabs.includes(t)) { open.tabs.push(t); t._conflict = open; }
    return;
  }
  const c = { path, tabs: tabs.slice(), el: null };
  _extConflicts.set(path, c);
  for (const t of c.tabs) t._conflict = c;
  let disk = null;
  try { disk = await api.readFile(path); } catch (_) { /* deleted: a save fails by itself */ }
  if (_extConflicts.get(path) !== c) return; // dropped meanwhile
  // `_diskText` is what the file held when the tab's edits began.
  if (disk == null || c.tabs.every(t => disk === t.content || disk === t._diskText)) {
    _endConflict(c);
    _saveHeldTabs(c);
    return;
  }
  c.disk = disk;
  _showConflictNotice(c);
}

let _unwatchedNotice = null;

// After a vault opens: the backend's watcher can fail to start (Linux inotify
// limits, some network drives), and only its log said so.
async function syncVaultWatchState() {
  let info = null;
  try { info = await api.getVaultFsInfo(); } catch (err) { console.warn('[watch] getVaultFsInfo failed:', err); }
  state.vaultUnwatched = !!info && info.watched === false;
  if (_unwatchedNotice) _unwatchedNotice.hide();
  // Stays until clicked: it holds for as long as the vault is open.
  _unwatchedNotice = state.vaultUnwatched ? new Notice(I18n.t('conflict.unwatched'), 0) : null;
}

// The one stretch that differs: replacing base[from, to) with `insert` gives
// `next`.
function _changedSpan(base, next) {
  const max = Math.min(base.length, next.length);
  let from = 0;
  while (from < max && base[from] === next[from]) from++;
  let tail = 0;
  while (tail < max - from && base[base.length - 1 - tail] === next[next.length - 1 - tail]) tail++;
  return { from, to: base.length - tail, insert: next.slice(from, next.length - tail) };
}

// The change that brings `theirs` into `mine`, both edited from `base`. Null
// when the two edits meet, where no order of them is surely the right one.
function _changeToMerge(base, mine, theirs) {
  if (typeof base !== 'string' || typeof mine !== 'string') return null;
  const m = _changedSpan(base, mine);
  const t = _changedSpan(base, theirs);
  if (t.to < m.from) return t;
  if (m.to >= t.from) return null;
  const shift = mine.length - base.length;
  return { from: t.from + shift, to: t.to + shift, insert: t.insert };
}

// The app itself wrote `disk` to the note while `tab` holds unsaved text for it
// (the other pane saved, a plugin edited it). Not worth a question when the two
// edits are in different places: keep both. Otherwise the user picks.
async function mergeOwnWrite(leaf, tab, disk) {
  if (tab._conflict || disk === tab._diskText || disk === tab.content) return;
  const handle = leaf.activeTabId === tab.id ? getEditorHandle(leaf.id) : null;
  const live = handle && handle._tabId === tab.id ? handle : null;
  const change = tab.type === 'md' && (!live || live.getDoc() === tab.content)
    ? _changeToMerge(tab._diskText, tab.content, disk) : null;
  if (!change) { await noteExternalChange(tab.path, [tab]); return; }
  tab._diskText = disk;
  if (live) {
    // Goes through the normal edit path, which schedules the save. Not the
    // user's own edit, so Cmd+Z leaves it alone.
    const { Transaction } = window.JasperEditor.modules['@codemirror/state'];
    live._view().dispatch({ changes: change, annotations: Transaction.addToHistory.of(false) });
    return;
  }
  tab.content = tab.content.slice(0, change.from) + change.insert + tab.content.slice(change.to);
  tab._renderedHtml = null;
  tab._version = (tab._version || 0) + 1;
  await saveActiveTab(tab.id, leaf.id);
}

// Resolves to false when some text could not be written.
async function _saveHeldTabs(c) {
  let ok = true;
  for (const t of c.tabs) {
    if (!t.dirty) continue;
    const leaf = _conflictLeafOf(t);
    if (leaf) {
      await saveActiveTab(t.id, leaf.id);
      if (t.dirty) ok = false;
      continue;
    }
    try { // its tab was closed while the question was open
      await api.writeFile(t.path, t.content, t);
      t.dirty = false;
      if (typeof _refreshOpenTabsForPath === 'function') await _refreshOpenTabsForPath(t.path);
    } catch (err) {
      ok = false;
      if (err.code === 'Changed') {
        // Yet another version: the next question is about that one.
        try { c.disk = await api.readFile(t.path); } catch (_) { /* gone */ }
        continue;
      }
      showToast(`Save failed: ${err.message || err.code}`);
    }
  }
  return ok;
}

async function _keepMine(c) {
  _endConflict(c);
  // The user chose to replace this version. The save below compares again, and
  // only yet another version may stop it.
  for (const t of c.tabs) t._diskText = c.disk;
  if (await _saveHeldTabs(c)) return;
  // A closed tab's text now lives only here: ask again rather than lose it.
  if (c.tabs.some(t => t.dirty && !_conflictLeafOf(t)) && !_extConflicts.has(c.path)) {
    _extConflicts.set(c.path, c);
    _showConflictNotice(c);
  }
}

async function _loadTheirs(c) {
  const path = c.tabs[0].path; // a rename re-points the tab
  let disk;
  try { disk = await api.readFile(path); } catch (err) {
    showToast(`${err.message || err.code}`);
    return; // still held
  }
  _endConflict(c);
  for (const t of c.tabs) {
    t.dirty = false;
    delete t._diskText;
  }
  _syncSiblingTabs({ path }, disk);
  for (const t of c.tabs) {
    const leaf = _conflictLeafOf(t);
    if (leaf) renderTabs(leaf.id);
  }
}

function _showConflictNotice(c) {
  let box = document.querySelector('.notice-container');
  if (!box) {
    box = document.createElement('div');
    box.className = 'notice-container';
    document.body.appendChild(box);
  }
  const el = document.createElement('div');
  el.className = 'notice mod-conflict';
  el.setAttribute('role', 'alert');
  const text = document.createElement('div');
  // A plugin view's tab is titled after the view ("Kanban"), not its file.
  const tab = c.tabs[0];
  const name = getView(tab.type)?._isPluginView ? tab.path : tab.title;
  text.textContent = I18n.t('conflict.message', { name: name || c.path });
  const buttons = document.createElement('div');
  buttons.className = 'notice-button-container';
  for (const [key, action] of [['conflict.keep_mine', _keepMine], ['conflict.load_theirs', _loadTheirs]]) {
    const btn = document.createElement('button');
    btn.className = 'notice-cta';
    btn.textContent = I18n.t(key);
    btn.addEventListener('click', () => action(c));
    buttons.appendChild(btn);
  }
  el.append(text, buttons);
  c.el = el;
  box.appendChild(el);
}

// For quit and vault switch: text of a closed tab is in no tab list.
function hasHeldConflicts() {
  return [..._extConflicts.values()].some(c => c.tabs.some(t => t.dirty));
}

// The window left the vault these belong to.
function dropExternalConflicts() {
  for (const c of [..._extConflicts.values()]) _endConflict(c);
}
