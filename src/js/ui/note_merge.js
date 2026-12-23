/* ═══════════════════════════════════════════════════════
   JASPER UI — note_merge.js
   File-tree multi-select (Cmd/Ctrl-click toggles, Shift-click
   selects a range) and the Note Composer merge flow:
   "Merge N notes into…" (pick a target) / "into new note".
   The backend `merge_notes` does the write, honors delete_mode,
   and retargets links (src-tauri/src/note_merge.rs).
   ═══════════════════════════════════════════════════════ */

'use strict';

if (typeof api !== 'undefined' && !api.mergeNotes) {
  api.mergeNotes = function (sources, target, createTarget, deleteMode) {
    return window.__TAURI__.core.invoke('merge_notes', { sources, target, createTarget, deleteMode })
      .catch(err => { throw _normaliseError(err); });
  };
}

const _treeSelection = new Set();
let _treeSelectAnchor = null;

function _treeIsSelected(rel) { return _treeSelection.has(rel); }

function _treeRefreshSelection() {
  document.querySelectorAll('#file-tree .file-item').forEach(el => {
    const on = _treeSelection.has(el.dataset.relPath);
    el.classList.toggle('selected', on);
    el.classList.toggle('is-selected', on); // Obsidian's name; renderFileTree sets both too
    if (on) el.setAttribute('aria-selected', 'true');
  });
}

function clearTreeSelection() {
  _treeSelection.clear();
  _treeRefreshSelection();
}

// A vault switch: a path of the old vault may name another note in the new one.
function resetTreeSelection() {
  _treeSelectAnchor = null;
  clearTreeSelection();
}

// Forget files that were deleted or renamed since they were clicked.
function _pruneTreeSelection() {
  const files = new Set(VAULT.filter(n => n.type === 'file').map(n => n.rel_path));
  for (const p of [..._treeSelection]) if (!files.has(p)) _treeSelection.delete(p);
  if (_treeSelectAnchor && !files.has(_treeSelectAnchor)) _treeSelectAnchor = null;
}

// Called first by file_tree.js's file click handler. Returns true when the
// click was a selection gesture (the caller must then NOT open the file).
function _treeSelectClick(e, item) {
  const toggle = e.metaKey || e.ctrlKey;
  if (!toggle && !e.shiftKey) {
    if (_treeSelection.size) clearTreeSelection();
    _treeSelectAnchor = item.rel_path;
    return false;
  }
  if (item.type === 'folder') return false;
  _pruneTreeSelection();
  // First modifier-click: the file the user was on joins the selection.
  if (!_treeSelection.size && _treeSelectAnchor && _treeSelectAnchor !== item.rel_path) {
    _treeSelection.add(_treeSelectAnchor);
  }
  if (e.shiftKey && _treeSelectAnchor) {
    // Rows on screen, not VAULT: that also holds the notes in closed folders
    // and those hidden by the filter, and a merge deletes what is selected.
    const files = Array.from(document.querySelectorAll('#file-tree .file-item'))
      .filter(el => el.dataset.kind === 'file').map(el => el.dataset.relPath);
    const a = files.indexOf(_treeSelectAnchor);
    const b = files.indexOf(item.rel_path);
    if (a >= 0 && b >= 0) {
      for (let i = Math.min(a, b); i <= Math.max(a, b); i++) _treeSelection.add(files[i]);
    } else {
      _treeSelection.add(item.rel_path);
    }
  } else if (_treeSelection.has(item.rel_path)) {
    _treeSelection.delete(item.rel_path);
  } else {
    _treeSelection.add(item.rel_path);
    _treeSelectAnchor = item.rel_path;
  }
  _treeRefreshSelection();
  return true;
}

function _selectedNotes() {
  _pruneTreeSelection();
  return Array.from(_treeSelection).filter(p => /\.md$/i.test(p));
}

// Extra context-menu rows for a right-click on a selected note.
function _treeMergeMenuItems(item) {
  const notes = _selectedNotes();
  if (!notes.length || !_treeSelection.has(item.rel_path)) return [];
  const count = notes.length;
  return [
    { label: I18n.t('merge.menu', { count }), action: () => startMergeSelectedNotes() },
    { label: I18n.t('merge.into_new', { count }), action: () => startMergeSelectedNotes({ intoNew: true }) },
    null,
  ];
}

// Entry point (context menu + "merge-selected-notes" command).
async function startMergeSelectedNotes(opts) {
  const sources = _selectedNotes();
  if (!sources.length) {
    showToast(I18n.t('merge.need_selection'));
    return null;
  }
  if (opts && opts.intoNew) {
    const name = await showPromptDialog(I18n.t('merge.new_note_prompt'), I18n.t('merge.default_name'));
    if (!name || !name.trim()) return null;
    let target = name.trim().replace(/^\/+/, '');
    if (!/\.md$/i.test(target)) target += '.md';
    // Same folder as the first selected note.
    const slash = sources[0].lastIndexOf('/');
    if (slash > 0 && !target.includes('/')) target = sources[0].slice(0, slash + 1) + target;
    return _confirmAndMerge(sources, target, true);
  }
  if (typeof openQuickSwitcher !== 'function') return null;
  openQuickSwitcher({
    filter: f => /\.md$/i.test(f.name) && !sources.includes(f.rel_path),
    onPick: f => { _confirmAndMerge(sources, f.rel_path, false); },
  });
  return null;
}

async function _confirmAndMerge(sources, target, createTarget) {
  const msg = I18n.t('merge.confirm', { count: sources.length, target: displayName(target) });
  // Tauri's dialog plugin makes window.confirm return a Promise: always await it.
  if (!(await window.confirm(msg))) return null;
  const mode = (state.vaultConfig && state.vaultConfig.delete_mode) || 'system';
  let report;
  try {
    report = await _mergeWithOpenTabs(sources, target, () => api.mergeNotes(sources, target, createTarget, mode));
  } catch (err) {
    showToast(I18n.t('merge.failed', { message: (err && (err.message || err.code)) || String(err) }));
    return null;
  }
  if (!report) return null; // a note could not be saved; saveActiveTab said so
  const problems = (report.sources || []).filter(s => s.error);
  const merged = (report.sources || []).filter(s => s.merged).length;
  if (problems.length) {
    showToast(I18n.t('merge.partial', {
      count: merged,
      detail: problems.map(p => `${displayName(p.source)}: ${p.error}`).join('; '),
    }));
  } else {
    showToast(I18n.t('merge.done', { count: merged, target: displayName(target) }));
  }
  clearTreeSelection();
  if (typeof reloadVaultTree === 'function') {
    try { await reloadVaultTree(); } catch (_) { /* tree refresh is best-effort */ }
  }
  if (typeof openFileInEditor === 'function') openFileInEditor(displayName(target), target);
  return report;
}

// Escape clears the selection (matches Obsidian).
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && _treeSelection.size) clearTreeSelection();
});
