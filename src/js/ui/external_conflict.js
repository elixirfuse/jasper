/* ═══════════════════════════════════════════════════════
   JASPER UI — external_conflict.js
   A note changed on disk while its tab holds unsaved text.
   Autosave used to warn and then overwrite the other version half a second
   later. The tab's saves are held instead (`tab._conflict`, checked in
   saveActiveTab / saveActiveCanvasTab) until the user picks a version.
   Without a file watcher nothing reports the change, so a save looks at the
   disk itself (mayOverwriteUnwatched). So does one with a pop-out window.
   Entry points: noteExternalChange, hasHeldConflicts, dropExternalConflicts,
   syncVaultWatchState, mayOverwriteUnwatched.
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

// Before a save in a vault without a watcher, or one that two windows show
// (the watcher's news of the other window's save takes most of a second, and
// a dirty tab ignores it): false when it must not go ahead,
// because the file changed since the edits began (the question is then on
// screen) or the tab was held, renamed or left meanwhile.
async function mayOverwriteUnwatched(tab) {
  let disk = null;
  try { disk = await api.readFile(tab.path); } catch (_) { /* gone: the save fails by itself */ }
  if (tab._conflict || tab._renaming || state.vaultSwitching) return false;
  if (disk == null || disk === tab.content || disk === tab._diskText) return true;
  await noteExternalChange(tab.path, [tab]);
  return false;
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
      await api.writeFile(t.path, t.content);
      t.dirty = false;
      if (typeof _refreshOpenTabsForPath === 'function') await _refreshOpenTabsForPath(t.path);
    } catch (err) {
      ok = false;
      showToast(`Save failed: ${err.message || err.code}`);
    }
  }
  return ok;
}

async function _keepMine(c) {
  _endConflict(c);
  // The user chose to replace this version. Without a watcher the save below
  // compares again, and only yet another version may stop it.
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
  text.textContent = I18n.t('conflict.message', { name: c.tabs[0].title || c.path });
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
