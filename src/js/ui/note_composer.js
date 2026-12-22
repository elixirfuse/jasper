/* ═══════════════════════════════════════════════════════
   JASPER UI — note_composer.js
   Obsidian Note Composer parity:
   - Single-file merge ("Merge current file with another file..." / file menu)
   - Extract current selection ("Extract current selection..." / editor menu)
   - Extract heading ("Extract this heading..." / editor menu)
   - Confirmation dialog with "Do not ask again"
   ═══════════════════════════════════════════════════════ */

'use strict';

let _ncConfirmCancel = null;

function cancelNoteComposerConfirm() {
  if (_ncConfirmCancel) _ncConfirmCancel();
}

function isNoteComposerEnabled() {
  const s = state.corePluginStates;
  return !s || s['note-composer'] !== false;
}

function _localNowTuple() {
  const d = new Date();
  return [
    d.getFullYear(),
    d.getMonth() + 1,
    d.getDate(),
    d.getHours(),
    d.getMinutes(),
    d.getSeconds(),
  ];
}

function _resolveNoteComposerTargetPath(query, sourcePath) {
  let target = String(query || '').trim().replace(/^\/+/, '');
  if (!target) return null;
  if (!/\.md$/i.test(target)) target += '.md';
  const slash = sourcePath ? sourcePath.lastIndexOf('/') : -1;
  if (slash > 0 && !target.includes('/')) {
    target = sourcePath.slice(0, slash + 1) + target;
  }
  return target;
}

function _sanitizeComposerTitle(raw) {
  return String(raw || '')
    .replace(/^#{1,6}\s+/, '')
    .replace(/[\\/:*?"<>|]/g, '')
    .trim();
}

function _ncInstructions(isMerge) {
  const isMac = typeof _isMac === 'function' ? _isMac() : /Mac/i.test(navigator.platform || '');
  const modKey = isMac ? '⌘ ↵' : 'Ctrl+↵';
  return [
    { key: modKey, label: I18n.t('note_composer.instruction_create_new') },
    { key: 'Shift+↵', label: I18n.t(isMerge ? 'note_composer.instruction_merge_top' : 'note_composer.instruction_prepend') },
  ];
}

function _confirmNoteComposerMerge(sourcePath, targetPath) {
  const cfg = state.vaultConfig || {};
  if (cfg.note_composer_confirm_merge === false) return Promise.resolve(true);

  let modal = $('note-composer-confirm-modal');
  if (!modal) {
    modal = document.createElement('div');
    modal.id = 'note-composer-confirm-modal';
    modal.className = 'modal-overlay hidden';
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    modal.setAttribute('aria-labelledby', 'nc-confirm-msg');
    modal.innerHTML = `
      <div class="confirm-dialog">
        <div class="confirm-dialog-message" id="nc-confirm-msg"></div>
        <label class="confirm-dialog-check">
          <input type="checkbox" id="nc-confirm-skip" />
          <span data-i18n-text="note_composer.dont_ask_again">Do not ask again</span>
        </label>
        <div class="confirm-dialog-actions">
          <button type="button" class="settings-btn" id="nc-confirm-cancel" data-i18n-text="generic.cancel">Cancel</button>
          <button type="button" class="settings-btn danger" id="nc-confirm-accept" data-i18n-text="note_composer.button_merge">Merge</button>
        </div>
      </div>`;
    document.body.appendChild(modal);
  }
  const msgEl = $('nc-confirm-msg');
  if (msgEl) {
    msgEl.textContent = I18n.t('note_composer.confirm_merge', {
      file: displayName(sourcePath),
      destination: displayName(targetPath),
    });
  }
  const skipBox = $('nc-confirm-skip');
  if (skipBox) skipBox.checked = false;
  const prevFocus = document.activeElement;
  translateDOMTree(modal);
  modal.classList.remove('hidden');
  setTimeout(() => $('nc-confirm-cancel')?.focus(), 0);

  return new Promise(resolve => {
    let done = false;
    const finish = (ok) => {
      if (done) return;
      done = true;
      _ncConfirmCancel = null;
      modal.classList.add('hidden');
      if (prevFocus && typeof prevFocus.focus === 'function') prevFocus.focus();
      if (ok && skipBox && skipBox.checked && typeof _setVaultConfigKey === 'function') {
        _setVaultConfigKey('note_composer_confirm_merge', false);
      }
      resolve(ok);
    };
    _ncConfirmCancel = () => finish(false);
    const cancelBtn = $('nc-confirm-cancel');
    const acceptBtn = $('nc-confirm-accept');
    if (cancelBtn) cancelBtn.onclick = () => finish(false);
    if (acceptBtn) acceptBtn.onclick = () => finish(true);
    modal.onclick = e => { if (e.target === modal) finish(false); };
  });
}

// Keep the open tabs of `relPath` from saving while the app writes that file
// itself, as a rename does. Returns the function that lets them go on.
// `except`: the tab whose own save this write is.
function _holdTabSaves(relPath, except) {
  const held = _openTabsUnder(relPath).filter(({ t }) => t !== except && t.path === relPath && !t._renaming);
  held.forEach(({ t }) => { t._renaming = true; });
  return () => {
    held.forEach(({ t }) => { delete t._renaming; });
    for (const { leaf, t } of held) if (t.dirty) saveActiveTab(t.id, leaf.id);
  };
}

// The app wrote `relPath`: show the new text in every tab of it but `except`,
// the one it came from. Unsaved text in a tab is kept (mergeOwnWrite).
async function _refreshOpenTabsForPath(relPath, except) {
  if (!relPath || !state.workspace || !state.workspace.root || !api || typeof api.readFile !== 'function') return;
  const leafIds = getAllLeafIds(state.workspace.root);
  const matching = [];
  for (const leafId of leafIds) {
    const leaf = findNodeById(state.workspace.root, leafId);
    if (!leaf) continue;
    for (const t of leaf.tabs) {
      if (t.path !== relPath || t === except) continue;
      if (t.type === 'md') matching.push({ leaf, tab: t });
      else if (window._pluginTextView?.(leafId, t)) await _refreshCleanTabFromDisk(leaf, t);
    }
  }
  if (!matching.length) return;
  // A tab saved while the file is read back holds newer text than this read.
  const startVer = new Map(matching.map(({ tab }) => [tab, tab._version || 0]));
  let freshText;
  try {
    freshText = await api.readFile(relPath);
  } catch (_) {
    return;
  }
  for (const { leaf, tab } of matching) {
    if (tab.dirty) { await mergeOwnWrite(leaf, tab, freshText); continue; }
    if ((tab._version || 0) !== startVer.get(tab)) continue;
    tab.content = freshText;
    tab._renderedHtml = null;
    tab._version = (tab._version || 0) + 1;
    tab.dirty = false;
    if (leaf.activeTabId === tab.id) {
      const handle = typeof getEditorHandle === 'function' ? getEditorHandle(leaf.id) : null;
      if (handle && typeof handle.loadDoc === 'function') {
        // loadDoc is not an edit: no dirty flag, no save, and Cmd+Z cannot
        // turn the note back into the pre-write text (setDoc was undoable).
        handle.loadDoc(freshText);
        if (typeof editorSaveTimers !== 'undefined') {
          clearTimeout(editorSaveTimers.get(leaf.id));
          editorSaveTimers.delete(leaf.id);
        }
        renderTabs(leaf.id);
      } else if (typeof renderEditorForActiveTab === 'function') {
        renderTabs(leaf.id);
        renderEditorForActiveTab(leaf.id);
      }
    } else {
      renderTabs(leaf.id);
    }
  }
}

// Write any unsaved edits of `relPath`'s open tabs, so a read-modify-write
// (Vault.process) starts from what the user actually typed.
async function _saveOpenTabsForPath(relPath) {
  if (!relPath || !state.workspace || typeof saveActiveTab !== 'function') return;
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    const leaf = findNodeById(state.workspace.root, leafId);
    for (const t of (leaf && leaf.tabs) || []) {
      if (t.path === relPath && t.dirty) await saveActiveTab(t.id, leafId);
    }
  }
}

// Every open tab of a vault text file the backend may rewrite (links in notes
// and canvases), plugin text views on such a file included.
function _openTextTabs() {
  if (!state || !state.workspace || !state.workspace.root) return [];
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .filter(Boolean)
    .flatMap(leaf => (leaf.tabs || []).map(t => ({ leaf, t })))
    .filter(({ leaf, t }) => t.path
      && (t.type === 'md' || t.type === 'canvas' || !!window._pluginTextView?.(leaf.id, t)));
}

// Before the backend rewrites notes across the vault: what the user typed has
// to be on disk, or the rewrite works from old text and the buffer then
// overwrites it.
async function _saveAllTextTabs() {
  for (const { leaf, t } of _openTextTabs()) {
    if (t.dirty) await saveActiveTab(t.id, leaf.id);
  }
}

// After it: those writes are hidden from the watcher, so an open tab would
// keep the old text and save it back. Unchanged files are a no-op.
function _refreshCleanTextTabs() {
  if (typeof _refreshCleanTabFromDisk !== 'function') return Promise.resolve();
  return Promise.all(_openTextTabs().filter(({ t }) => !t.dirty)
    .map(({ leaf, t }) => _refreshCleanTabFromDisk(leaf, t)));
}

// Run a merge with the open tabs in step. Resolves null, without merging, when
// a note involved cannot be saved: the merge deletes the sources, so their
// unsaved text would be gone.
async function _mergeWithOpenTabs(sources, target, run) {
  await _saveAllTextTabs();
  const involved = new Set([...sources, target]);
  const held = _openTextTabs().filter(({ t }) => involved.has(t.path));
  if (held.some(({ t }) => t.dirty)) return null;
  // Hold their saves while the merge runs, as a rename does.
  held.forEach(({ t }) => { t._renaming = true; });
  let report = null;
  try {
    report = await run();
  } finally {
    held.forEach(({ t }) => { delete t._renaming; });
    if (!report) {
      for (const { leaf, t } of held) if (t.dirty) saveActiveTab(t.id, leaf.id);
    }
  }
  const kept = new Set((report.sources || []).filter(s => s.deleted === false).map(s => s.source));
  sources.filter(s => !kept.has(s)).forEach(_closeTabsForPath);
  await _refreshOpenTabsForPath(report.target || target);
  await _refreshCleanTextTabs();
  return report;
}

function _closeTabsForPath(relPath) {
  if (!state.workspace || !state.workspace.root) return;
  const leafIds = getAllLeafIds(state.workspace.root);
  for (const leafId of leafIds) {
    const leaf = findNodeById(state.workspace.root, leafId);
    if (!leaf) continue;
    const doomed = leaf.tabs.filter(t => t.path === relPath).map(t => t.id);
    for (const tabId of doomed) {
      closeTabInLeaf(state.workspace, leafId, tabId);
      _afterTreeMutation(leafId);
    }
  }
}

async function startMergeCurrentFile(sourceRelOpt) {
  if (!isNoteComposerEnabled()) return null;
  const activeTab = typeof _activeTab === 'function' ? _activeTab() : null;
  const sourcePath = sourceRelOpt || (activeTab && activeTab.path && /\.md$/i.test(activeTab.path) ? activeTab.path : null);
  if (!sourcePath) {
    showToast(I18n.t('note_composer.need_active_md'));
    return null;
  }
  if (typeof openQuickSwitcher !== 'function') return null;

  openQuickSwitcher({
    placeholder: I18n.t('note_composer.prompt_select_target'),
    allowCreate: true,
    instructions: _ncInstructions(true),
    filter: f => /\.md$/i.test(f.name) && f.rel_path !== sourcePath,
    onPick: async (picked, meta) => {
      const m = meta || {};
      let target = null;
      let createTarget = false;
      if (picked && picked.rel_path && !m.modKey) {
        target = picked.rel_path;
      } else {
        target = _resolveNoteComposerTargetPath(m.query || '', sourcePath);
        if (!target || target === sourcePath) return;
        createTarget = !VAULT.some(n => n.type === 'file' && n.rel_path.toLowerCase() === target.toLowerCase());
      }
      if (!target || target === sourcePath) return;

      const confirmed = await _confirmNoteComposerMerge(sourcePath, target);
      if (!confirmed) return;

      const mode = (state.vaultConfig && state.vaultConfig.delete_mode) || 'trash';
      let report;
      try {
        report = await _mergeWithOpenTabs([sourcePath], target, () => api.mergeNotes([sourcePath], target, createTarget, mode, {
          singleMode: true,
          prepend: !!m.shiftKey,
          localNow: _localNowTuple(),
        }));
      } catch (err) {
        showToast(I18n.t('merge.failed', { message: (err && (err.message || err.code)) || String(err) }));
        return;
      }
      if (!report) return; // a save failed and was toasted
      if (typeof reloadVaultTree === 'function') {
        try { await reloadVaultTree(); } catch (_) {}
      }
      if (typeof openFileInEditor === 'function') {
        openFileInEditor(displayName(report.target || target), report.target || target);
      }
      showToast(I18n.t('note_composer.merge_done', {
        file: displayName(sourcePath),
        destination: displayName(target),
      }));
    },
  });
  return null;
}

function _activeEditableMdView() {
  const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
  if (!leaf) return null;
  const tab = leaf.tabs.find(t => t.id === leaf.activeTabId);
  if (!tab || tab.type !== 'md' || !tab.path || tab.readingView) return null;
  const handle = typeof getEditorHandle === 'function' ? getEditorHandle(leaf.id) : null;
  const view = handle && typeof handle._view === 'function' ? handle._view() : null;
  if (!handle || !view) return null;
  return { leaf, tab, handle, view };
}

function _runExtractPicker(ctx, defaultName) {
  const { leaf, tab, view } = ctx;
  const sel = view.state.selection.main;
  if (!sel || sel.from >= sel.to) {
    showToast(I18n.t('note_composer.need_selection'));
    return;
  }
  const startUtf16 = sel.from;
  const endUtf16 = sel.to;

  openQuickSwitcher({
    placeholder: I18n.t('note_composer.prompt_select_target'),
    initialValue: defaultName || '',
    allowCreate: true,
    instructions: _ncInstructions(false),
    filter: f => /\.md$/i.test(f.name) && f.rel_path !== tab.path,
    onPick: async (picked, meta) => {
      const m = meta || {};
      let target = null;
      let createTarget = false;
      if (picked && picked.rel_path && !m.modKey) {
        target = picked.rel_path;
      } else {
        target = _resolveNoteComposerTargetPath(m.query || '', tab.path);
        if (!target || target === tab.path) return;
        createTarget = !VAULT.some(n => n.type === 'file' && n.rel_path.toLowerCase() === target.toLowerCase());
      }
      if (!target || target === tab.path) return;

      if (typeof flushPendingSave === 'function') flushPendingSave(leaf.id);
      await _saveAllTextTabs();
      // Extract cuts from the file on disk: with either note unsaved it would
      // cut the wrong text or drop what was typed (the save error is toasted).
      if (_openTextTabs().some(({ t }) => t.dirty && (t.path === tab.path || t.path === target))) return;
      let report;
      try {
        report = await api.extractNoteSection({
          source: tab.path,
          target,
          createTarget,
          startUtf16,
          endUtf16,
          prepend: !!m.shiftKey,
          localNow: _localNowTuple(),
        });
      } catch (err) {
        showToast(I18n.t('note_composer.extract_failed', { message: (err && (err.message || err.code)) || String(err) }));
        return;
      }

      // Sync live CM6 buffer without marking dirty (backend already wrote disk).
      // Only while the pane still shows this note: after a tab switch the
      // handle belongs to another one.
      if (leaf.activeTabId === tab.id) {
        // Read again: the pane may have been rebuilt around the same tab.
        const live = getEditorHandle(leaf.id);
        if (live) live.setDoc(report.new_source_content);
        if (typeof editorSaveTimers !== 'undefined') {
          clearTimeout(editorSaveTimers.get(leaf.id));
          editorSaveTimers.delete(leaf.id);
        }
      }
      tab.content = report.new_source_content;
      tab._renderedHtml = null;
      tab._version = (tab._version || 0) + 1;
      tab.dirty = false;
      renderTabs(leaf.id);
      const titleEl = _leafEl(leaf.id, 'active-file-title');
      if (titleEl && leaf.activeTabId === tab.id) titleEl.textContent = tab.title;
      await _refreshOpenTabsForPath(report.target || target);
      await _refreshCleanTextTabs(); // the source open in another pane

      if (typeof reloadVaultTree === 'function') {
        try { await reloadVaultTree(); } catch (_) {}
      }
      showToast(I18n.t('note_composer.extract_done', { destination: displayName(target) }));
    },
  });
}

function startExtractSelection() {
  if (!isNoteComposerEnabled()) return null;
  const ctx = _activeEditableMdView();
  if (!ctx) {
    showToast(I18n.t('note_composer.need_selection'));
    return null;
  }
  const sel = ctx.view.state.selection.main;
  if (!sel || sel.from >= sel.to) {
    showToast(I18n.t('note_composer.need_selection'));
    return null;
  }
  const firstLine = ctx.view.state.sliceDoc(sel.from, sel.to).split(/\r?\n/)[0] || '';
  const headingMatch = /^#{1,6}\s+(.+)/.exec(firstLine);
  const defaultName = headingMatch ? _sanitizeComposerTitle(headingMatch[1]) : '';
  _runExtractPicker(ctx, defaultName);
  return null;
}

function findHeadingSectionRange(doc, lineNumber) {
  const line = doc.line(lineNumber);
  const m = /^(#{1,6})\s+(.+)/.exec(line.text);
  if (!m) return null;
  const level = m[1].length;
  const headingTitle = _sanitizeComposerTitle(m[2]);
  const start = line.from;
  let end = doc.length;
  let inFence = false;
  let fenceChar = '';

  for (let ln = lineNumber + 1; ln <= doc.lines; ln++) {
    const cur = doc.line(ln);
    const trimmed = cur.text.trimStart();
    if (inFence) {
      if (trimmed.startsWith(fenceChar.repeat(3))) inFence = false;
      continue;
    }
    if (trimmed.startsWith('```') || trimmed.startsWith('~~~')) {
      fenceChar = trimmed[0];
      inFence = true;
      continue;
    }
    const hm = /^(#{1,6})\s+/.exec(trimmed);
    if (hm && hm[1].length <= level) {
      end = cur.from;
      break;
    }
  }
  if (end > start && doc.sliceString(end - 1, end) === '\n') end--;
  return { headingTitle, from: start, to: end };
}

function startExtractHeading() {
  if (!isNoteComposerEnabled()) return null;
  const ctx = _activeEditableMdView();
  if (!ctx) {
    showToast(I18n.t('note_composer.no_heading'));
    return null;
  }
  const { view } = ctx;
  const headPos = view.state.selection.main.head;
  const line = view.state.doc.lineAt(headPos);
  const range = findHeadingSectionRange(view.state.doc, line.number);
  if (!range || range.from >= range.to) {
    showToast(I18n.t('note_composer.no_heading'));
    return null;
  }
  view.dispatch({ selection: { anchor: range.from, head: range.to } });
  _runExtractPicker(ctx, range.headingTitle);
  return null;
}

// Editor context menu for Note Composer ("Extract current selection...", "Extract this heading...")
document.addEventListener('contextmenu', e => {
  if (!isNoteComposerEnabled()) return;
  const body = e.target && e.target.closest && e.target.closest('[data-role="editor-body"]');
  if (!body) return;
  const ctx = _activeEditableMdView();
  if (!ctx) return;
  const leafEl = body.closest('.workspace-leaf');
  if (!leafEl || leafEl.dataset.leafId !== ctx.leaf.id) return;

  const { view } = ctx;
  const sel = view.state.selection.main;
  const hasSelection = !!(sel && sel.from < sel.to && view.state.sliceDoc(sel.from, sel.to).trim());
  const curLine = view.state.doc.lineAt(sel.head);
  const onHeading = /^(#{1,6})\s+/.test(curLine.text);
  if (!hasSelection && !onHeading) return;

  e.preventDefault();
  e.stopPropagation();
  const items = [];
  if (hasSelection) {
    items.push({ label: I18n.t('commands.note-composer-extract-selection'), action: () => startExtractSelection() });
  }
  if (onHeading) {
    items.push({ label: I18n.t('commands.note-composer-extract-heading'), action: () => startExtractHeading() });
  }
  if (typeof showContextMenu === 'function') {
    showContextMenu(e.clientX, e.clientY, items);
  }
});
