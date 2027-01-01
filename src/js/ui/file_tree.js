/* ═══════════════════════════════════════════════════════
   JASPER UI — file_tree.js
   Vault file tree rendering, rename, and no-vault placeholders.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── File tree ────────────────────────────────────────────
// Determines whether an item at `childDepth` is a visible descendant of a
// folder at `parentDepth`.  We walk the flat array: a folder is collapsed
// when item.open === false, so any node whose parent folder is collapsed
// should be hidden.
function isNodeVisible(index) {
  const item = VAULT[index];
  // Walk backwards up the *real* ancestor chain: the nearest node shallower
  // than our current threshold is the parent, then its parent, and so on.
  // Narrowing `threshold` each step is what keeps an unrelated closed folder
  // at the same depth (a sibling's subtree) from being mistaken for an ancestor.
  let threshold = item.depth;
  for (let i = index - 1; i >= 0 && threshold > 0; i--) {
    const a = VAULT[i];
    if (a.depth < threshold) {
      if (a.type === 'folder' && a.open === false) return false;
      threshold = a.depth;
    }
  }
  return true;
}

// Collapse visibility for every VAULT index in one O(N) pass. Same rule as
// isNodeVisible (a node is hidden when any real ancestor is a closed folder),
// but VAULT is depth-first so a depth stack holds the ancestor chain and a
// counter tracks how many entries on it are closed folders. isNodeVisible per
// node walked back to the root each time: O(N^2) on a large flat folder.
function _treeCollapseVisibility() {
  const visible = new Array(VAULT.length);
  const stack = [];
  let closed = 0;
  const isClosed = n => n.type === 'folder' && n.open === false;
  for (let i = 0; i < VAULT.length; i++) {
    const n = VAULT[i];
    while (stack.length && stack[stack.length - 1].depth >= n.depth) {
      if (isClosed(stack.pop())) closed--;
    }
    visible[i] = closed === 0;
    stack.push(n);
    if (isClosed(n)) closed++;
  }
  return visible;
}

function renderFileTree() {
  const tree = $('file-tree');
  if (!tree) return;
  window._keepTreeAdditions?.(); // icons plugins put into rows (obsidian/file_explorer.js)
  tree.innerHTML = '';

  if (VAULT.length === 0) {
    if (typeof state !== 'undefined' && state.vaultOpen === true) {
      tree.innerHTML = `<div class="empty-state" data-i18n-text="vault.empty_vault">${_escapeHtml(typeof I18n !== 'undefined' ? I18n.t('vault.empty_vault') : 'Vault is empty')}</div>`;
      if (typeof translateDOMTree === 'function') translateDOMTree(tree);
    } else {
      // No vault selected — placeholder rendered by bite 3 (renderFileTreePlaceholder).
      renderFileTreePlaceholder(tree);
    }
    return;
  }

  // Active filter: show exactly the matched set (collapse state ignored).
  const filterSet = _treeFilterVisibleSet();
  if (filterSet && filterSet.size === 0) {
    tree.innerHTML = `<div class="empty-state" data-i18n-text="generic.no_matching">${_escapeHtml(I18n.t('generic.no_matching'))}</div>`;
    return;
  }

  const collapseVisible = filterSet ? null : _treeCollapseVisibility();
  VAULT.forEach((item, index) => {
    if (filterSet ? !filterSet.has(index) : !collapseVisible[index]) return;

    const el = document.createElement('div');
    // Obsidian compat classes: themes/plugins target .tree-item-self and
    // .nav-file-title / .nav-folder-title.
    el.className = `file-item tree-item-self depth-${item.depth} ${item.type === 'folder' ? 'nav-folder-title' : 'nav-file-title'}`;
    // Logical property so tree indentation flips with dir="rtl".
    el.style.paddingInlineStart = `${8 + item.depth * 16}px`;
    el.setAttribute('role', 'treeitem');
    el.setAttribute('tabindex', '0');
    el.setAttribute('aria-selected', 'false');
    // Drop-target resolution (folder_drop.js) + multi-select (note_merge.js).
    el.dataset.relPath = item.rel_path;
    // Obsidian's attribute: snippets and plugins select rows by [data-path].
    el.dataset.path = item.rel_path;
    el.dataset.kind = item.type;
    if (typeof _treeIsSelected === 'function' && _treeIsSelected(item.rel_path)) el.classList.add('selected', 'is-selected');

    if (item.type === 'folder') {
      // Chevron rotates when folder is open.
      const isOpen = item.open || filterSet;
      // Obsidian marks the collapsed state on the icon as well as the row.
      // The icons share one element: Iconize skips a row with over two children.
      const chevronClass = (isOpen ? 'folder-chevron open' : 'folder-chevron is-collapsed') + ' tree-item-icon collapse-icon';
      el.innerHTML = `
        <div class="nav-folder-icons">
          <svg class="${chevronClass}" viewBox="0 0 24 24"><polyline points="9 18 15 12 9 6"/></svg>
          <svg class="nav-folder-icon" viewBox="0 0 24 24"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
        </div>
        <span class="tree-item-inner nav-folder-title-content">${_escapeHtml(item.name)}</span>
      `;
      if (!isOpen) el.classList.add('is-collapsed');
      el.addEventListener('click', () => {
        $$('.file-item').forEach(e => {
          e.classList.remove('active', 'is-active');
          e.setAttribute('aria-selected', 'false');
        });
        el.classList.add('active', 'is-active');
        el.setAttribute('aria-selected', 'true');
        // Toggle the open flag and re-render so children appear/disappear.
        item.open = !item.open;
        renderFileTree();
      });
    } else {
      const icon = item.name.endsWith('.canvas')
        ? `<svg class="nav-file-icon" viewBox="0 0 24 24"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
        : `<svg class="nav-file-icon" viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
      const displayName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      el.innerHTML = `${icon}<span class="tree-item-inner nav-file-title-content">${_escapeHtml(displayName)}</span>`;
      el.draggable = true;
      el.addEventListener('dragstart', (ev) => {
        if (ev.dataTransfer) {
          ev.dataTransfer.setData('application/x-jasper-file', JSON.stringify({ rel_path: item.rel_path, name: item.name }));
          ev.dataTransfer.setData('text/plain', item.rel_path);
          ev.dataTransfer.effectAllowed = 'copy';
        }
        // What plugins look at while the pointer moves (obsidian/fold_drag.js).
        const app = window.__pluginApp;
        const file = app?.vault?.getFileByPath?.(item.rel_path);
        if (file && app.dragManager) app.dragManager.draggable = app.dragManager.dragFile(ev, file, 'file-explorer');
      });

      el.addEventListener('click', (ev) => {
        // Cmd/Ctrl-click / Shift-click build a multi-selection instead of
        // opening (note_merge.js).
        if (typeof _treeSelectClick === 'function' && _treeSelectClick(ev, item)) return;
        $$('.file-item').forEach(e => {
          e.classList.remove('active', 'is-active');
          e.setAttribute('aria-selected', 'false');
        });
        el.classList.add('active', 'is-active');
        el.setAttribute('aria-selected', 'true');
        openFileInEditor(displayName, item.rel_path);
      });
    }

    el.addEventListener('contextmenu', e => {
      e.preventDefault();
      // Stop the right-button mousedown from reaching the global mousedown /
      // active-leaf-focus path (events.js), which would otherwise focus the
      // permanently-editable inline title behind the menu and arm a rename
      // on the next focusout (EH-0003).
      e.stopPropagation();
      const relPath = item.rel_path;
      const openName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      const isFile = item.type !== 'folder';
      const mergeItems = typeof _treeMergeMenuItems === 'function' ? _treeMergeMenuItems(item) : [];
      const singleMergeItem = (!mergeItems.length && isFile && /\.md$/i.test(relPath)
        && typeof isNoteComposerEnabled === 'function' && isNoteComposerEnabled()
        && typeof startMergeCurrentFile === 'function')
        ? [{ label: I18n.t('note_composer.action_merge_file'), action: () => startMergeCurrentFile(relPath) }]
        : [];
      const menuItems = [
        ...mergeItems,
        ...singleMergeItem,
        ...(isFile ? [
          { label: I18n.t('menu.open_new_tab'), action: () => openFileInEditor(openName, relPath, null, { newTab: true }) },
          { label: I18n.t('menu.open_right'), action: () => openFileInEditor(openName, relPath, null, { splitDirection: 'horizontal' }) },
          ...(/\.md$/i.test(relPath) && typeof openExportModal === 'function' ? [
            { label: I18n.t('file_tree.export_note'), action: () => openExportModal({ scope: 'single-note', scopePath: relPath }) },
            { label: I18n.t('file_tree.export_pdf'), action: () => { if (typeof exportNoteToPdf === 'function') exportNoteToPdf(relPath); } },
          ] : []),
          ...(typeof isPublishEnabled === 'function' && isPublishEnabled() ? [
            { label: I18n.t('publish.action_publish_file'), action: () => publishCurrentFile(relPath) },
          ] : []),
          // Notes keep local snapshots; anything else has a history only
          // while the vault syncs.
          ...(/\.md$/i.test(relPath) || (typeof syncConnected === 'function' && syncConnected())
            ? [{ label: I18n.t('history.open'), action: () => { if (typeof openFileRecovery === 'function') openFileRecovery(relPath); } }]
            : []),
          null,
        ] : [
          ...(typeof openExportModal === 'function' ? [
            { label: I18n.t('file_tree.export_folder'), action: () => openExportModal({ scope: 'folder', scopePath: relPath }) },
            null,
          ] : []),
        ]),
        ...(state.activeVaultPath ? [{ label: I18n.t('menu.copy_path'), action: () => _copyText(_absoluteVaultPath(relPath)) }] : []),
        { label: I18n.t('menu.copy_relative_path'), action: () => _copyText(relPath) },
        null,
        {
          label: I18n.t('menu.rename'),
          action: () => startRename(item, relPath, el),
        },
        {
          label: I18n.t('generic.delete'),
          danger: true,
          action: () => api.deleteEntryConfirmed(relPath)
            .then(ok => { if (ok) { _closeTabsForDeletedPath(relPath); reloadVaultTree(); } })
            .catch(err => showToast(I18n.t('toast.delete_failed', { reason: err.message || err.code }))),
        },
      ];
      if (window.__pluginApp?.workspace && typeof Menu === 'function') {
        const pluginMenu = new Menu();
        const tTarget = isFile
          ? (window.__pluginApp.vault.getAbstractFileByPath(relPath) || new TFile(window.__pluginApp.vault, relPath))
          : (window.__pluginApp.vault.getFolderByPath(relPath) || new TFolder(window.__pluginApp.vault, relPath));
        window.__pluginApp.workspace.trigger('file-menu', pluginMenu, tTarget, 'file-explorer-context-menu', window.__pluginApp.workspace.activeLeaf);
        if (pluginMenu._items.length > 0) {
          menuItems.push(null, ...pluginMenu._toContextMenuItems());
        }
      }
      showContextMenu(e.clientX, e.clientY, menuItems);
    });

    tree.appendChild(el);
  });
  window._restoreTreeAdditions?.(tree);
}

// `rel` below the open vault's folder, written the way the OS writes paths.
function _absoluteVaultPath(rel) {
  // Windows: the registry holds the canonical `\\?\C:\...` or `\\?\UNC\host\...`.
  const root = state.activeVaultPath
    .replace(/^\\\\\?\\UNC\\/i, '\\\\')
    .replace(/^\\\\\?\\(?=[a-z]:)/i, '')
    .replace(/[\\/]+$/, '');
  // Elsewhere a backslash can be part of a folder's name.
  return /^([a-z]:|\\\\)/i.test(root) ? `${root}\\${rel.replace(/\//g, '\\')}` : `${root}/${rel}`;
}

async function _copyText(text) {
  try {
    await navigator.clipboard.writeText(text);
    showToast(I18n.t('file_recovery.copied'));
  } catch (err) {
    showToast(String((err && err.message) || err));
  }
}

// ── File-tree filter ─────────────────────────────────────
// Space-separated tokens, AND-ed, matched accent-folded (foldText) against
// the FULL vault-relative path; folders match with a trailing '/'. `-term`
// excludes. A token ending in '/' is a folder-segment match, so
// `-Archive/` hides that folder's whole subtree but not `MyArchive/`.
// Ancestors of every shown node are shown so matches keep their context.
let _treeFilterQuery = '';

function parseTreeFilter(query) {
  const include = [], exclude = [];
  for (const tok of String(query || '').trim().split(/\s+/)) {
    if (tok.startsWith('-')) {
      if (tok.length > 1) exclude.push(foldText(tok.slice(1)));
    } else if (tok) {
      include.push(foldText(tok));
    }
  }
  return { include, exclude };
}

function _treeTokenHits(path, tok) {
  return tok.endsWith('/') ? ('/' + path).includes('/' + tok) : path.includes(tok);
}

function treeFilterMatches(relPath, isFolder, f) {
  const p = foldText(relPath) + (isFolder ? '/' : '');
  return f.include.every(t => _treeTokenHits(p, t)) && !f.exclude.some(t => _treeTokenHits(p, t));
}

// Set of VAULT indices to render, or null when no filter is active. VAULT is
// a depth-first flat list, so a depth stack gives each node's ancestors in O(N).
function _treeFilterVisibleSet() {
  if (!_treeFilterQuery.trim()) return null;
  const f = parseTreeFilter(_treeFilterQuery);
  if (!f.include.length && !f.exclude.length) return null;
  const visible = new Set();
  const stack = []; // indices of the current ancestor chain
  VAULT.forEach((n, i) => {
    while (stack.length && VAULT[stack[stack.length - 1]].depth >= n.depth) stack.pop();
    // With include terms a folder appears only via a matching descendant or
    // its own path; with only exclusions every non-excluded node shows.
    if (treeFilterMatches(n.rel_path, n.type === 'folder', f)) {
      visible.add(i);
      stack.forEach(a => visible.add(a));
    }
    if (n.type === 'folder') stack.push(i);
  });
  return visible;
}

function setFileTreeFilter(query) {
  _treeFilterQuery = String(query || '');
  renderFileTree();
}

// Typing is debounced: each render rebuilds the whole tree DOM, so rendering
// on every keystroke in a large vault stalls input. Escape clears immediately.
const _TREE_FILTER_DEBOUNCE_MS = 120;
let _treeFilterTimer = null;
document.addEventListener('input', e => {
  if (!e.target || e.target.id !== 'file-tree-filter') return;
  const value = e.target.value;
  clearTimeout(_treeFilterTimer);
  _treeFilterTimer = setTimeout(() => {
    _treeFilterTimer = null;
    setFileTreeFilter(value);
  }, _TREE_FILTER_DEBOUNCE_MS);
});
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && e.target && e.target.id === 'file-tree-filter' && e.target.value) {
    clearTimeout(_treeFilterTimer);
    _treeFilterTimer = null;
    e.target.value = '';
    setFileTreeFilter('');
  }
});

// ── Rename with [[wikilink]] rewriting (EH-0019) ─────────
// Point every open tab at `oldRel` (or under it, for a folder rename) to the
// new path. Titles follow only when they still match the old basename, so a
// user-set tab title is kept.
function _remapOpenTabsForRename(oldRel, newRel) {
  // Every rename route ends here, so what else holds paths follows too.
  // Both load after this file, and pop-outs and fixtures may lack them.
  if (typeof remapBookmarksForRename === 'function') remapBookmarksForRename(oldRel, newRel);
  if (typeof remapSidebarViewPins === 'function') remapSidebarViewPins(oldRel, newRel);
  if (!state || !state.workspace || typeof getAllLeafIds !== 'function') return;
  const prefix = oldRel + '/';
  const oldBase = oldRel.split('/').pop().replace(/\.[^/.]+$/, '');
  const newBase = newRel.split('/').pop().replace(/\.[^/.]+$/, '');
  getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .filter(Boolean)
    .forEach(leaf => {
      let changed = false;
      let recentred = false;
      for (const t of leaf.tabs || []) {
        // A local graph has no path, only the note it is drawn around.
        if (t.type === 'graph' && t.center && (t.center === oldRel || t.center.startsWith(prefix))) {
          t.center = newRel + t.center.slice(oldRel.length);
          t.title = `${I18n.t('view.local_graph_title')}: ${displayName(t.center)}`;
          changed = true;
          if (t.id === leaf.activeTabId) recentred = true;
        }
        if (typeof t.path !== 'string') continue;
        if (t.path === oldRel) {
          if (t.title === oldBase) {
            t.title = newBase;
            if (t.id === leaf.activeTabId) _showRenamedTitle(leaf.id, t, oldBase);
          }
          t.path = newRel;
          changed = true;
        } else if (t.path.startsWith(prefix)) {
          t.path = newRel + t.path.slice(oldRel.length);
          changed = true;
        }
      }
      if (changed && typeof renderTabs === 'function') renderTabs(leaf.id);
      if (changed && typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
      if (recentred && typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(leaf.id);
    });
}

// The names above the note. An inline title left on the old name renames the
// note back as soon as it loses focus; one the user is editing is left alone.
function _showRenamedTitle(leafId, tab, oldTitle) {
  if (typeof _leafEl !== 'function') return;
  const titleEl = _leafEl(leafId, 'active-file-title');
  if (titleEl) titleEl.textContent = tab.title + (tab.dirty ? ' •' : '');
  const inlineTitleEl = _leafEl(leafId, 'inline-title');
  if (inlineTitleEl && inlineTitleEl.textContent === oldTitle) inlineTitleEl.textContent = tab.title;
}

// Open tabs showing `rel` or anything under it (a folder): [{ leaf, t }].
function _openTabsUnder(rel) {
  if (!state || !state.workspace || typeof getAllLeafIds !== 'function') return [];
  const prefix = rel + '/';
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .filter(Boolean)
    .flatMap(leaf => (leaf.tabs || []).map(t => ({ leaf, t })))
    .filter(({ t }) => typeof t.path === 'string' && (t.path === rel || t.path.startsWith(prefix)));
}

// Every rename goes through here. The tabs keep the OLD path until the backend
// rename resolves, which takes seconds with a vault-wide link rewrite (or
// while the update-links prompt is up): a save in that window wrote the old
// path and recreated the note beside the renamed one. Save first, hold saves
// while the rename runs (saveActiveTab skips `_renaming` tabs and keeps them
// dirty), re-point the tabs on success, then save what was typed meanwhile.
async function _renameWithOpenTabs(oldRel, newRel, run) {
  const open = _openTabsUnder(oldRel);
  // Every open note, not just the renamed one: any of them may hold a link
  // the backend is about to rewrite. note_composer.js loads later.
  if (typeof _saveAllTextTabs === 'function') await _saveAllTextTabs();
  for (const { leaf, t } of open) {
    if (t.dirty && typeof saveActiveTab === 'function') await saveActiveTab(t.id, leaf.id);
  }
  open.forEach(({ t }) => { t._renaming = true; });
  try {
    const res = await run();
    const to = (res && res.new_rel) || newRel;
    _remapOpenTabsForRename(oldRel, to);
    window.__pluginApp?.vault?._noteRenamed?.(oldRel, to);
    if (typeof _refreshCleanTextTabs === 'function') await _refreshCleanTextTabs();
    return res;
  } finally {
    open.forEach(({ t }) => { delete t._renaming; });
    for (const { leaf, t } of open) {
      if (t.dirty && typeof saveActiveTab === 'function') saveActiveTab(t.id, leaf.id);
    }
  }
}

// After a confirmed delete: close the deleted file's tabs (and those under a
// deleted folder). Their unsaved edits are dropped on purpose: a pending or
// later save would write the path again and bring the note back.
function _closeTabsForDeletedPath(rel) {
  const open = _openTabsUnder(rel);
  open.forEach(({ t }) => { t.dirty = false; });
  for (const { leaf, t } of open) {
    if (typeof closeTabInLeaf !== 'function') break;
    closeTabInLeaf(state.workspace, leaf.id, t.id);
    if (typeof _afterTreeMutation === 'function') _afterTreeMutation(leaf.id);
  }
  if (open.length && typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
}

// Prompt for a new name, rename on the backend (which also rewrites any
// [[wikilinks]] pointing at the old name across the vault), refresh the tree,
// and toast how many links were updated.
async function startRename(item, relPath, el) {
  const isFolder = item.type === 'folder';
  // Only the last dot, and only of a file: `v1.2` is a whole folder name.
  const ext = isFolder ? '' : (relPath.match(/\.[^/.]+$/) || [''])[0];
  // Strip the extension for the editable prompt value (matches Obsidian UX).
  const current = relPath.slice(0, relPath.length - ext.length);
  const newName = await showPromptDialog(I18n.t('menu.rename'), current);
  if (newName == null || newName.trim() === '' || newName.trim() === current) return;

  // Re-attach the original extension for files (folders have none).
  let newRel = newName.trim();
  if (!newRel.toLowerCase().endsWith(ext.toLowerCase())) newRel += ext;

  if (!window.__TAURI__) return; // headless: no backend
  try {
    const updateLinks = await _shouldUpdateLinksOnRename(relPath, newRel, isFolder);
    // Re-points open tabs before anything else reads them: a later save would
    // otherwise write to the old path (recreating the note) and the watcher
    // and reading-view reads would miss the file.
    const res = await _renameWithOpenTabs(relPath, newRel,
      () => api.renameEntry(relPath, newRel, updateLinks));
    if (res.links_rewritten > 0) {
      const key = res.links_rewritten === 1 ? 'toast.renamed_links_one' : 'toast.renamed_links_other';
      showToast(I18n.t(key, { count: res.links_rewritten }));
    } else {
      showToast(I18n.t('toast.renamed'));
    }
    // Refresh the tree from the backend (paths/links may have changed).
    const nodes = await api.readVaultTree();
    const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
    VAULT = nodes.map(n => toVaultNode(n, openFolders));
    renderFileTree();
    updateBacklinkCount();
    renderPropertiesPanel();
  } catch (err) {
    showToast(I18n.t('toast.rename_failed', { reason: err.message || err.code }));
  }
}

// ── No-vault placeholder ─────────────────────────────────
function renderFileTreePlaceholder(tree) {
  const wrapper = document.createElement('div');
  wrapper.className = 'file-tree-empty';
  wrapper.innerHTML = `
    <p data-i18n-text="vault.none_open">No vault open</p>
    <button class="settings-btn primary open-vault-btn" type="button" data-i18n-text="vault.manage">Manage vaults</button>
  `;
  // Route through the vault manager (list/create/open) rather than the raw
  // folder picker — it's the single entry point for every vault action now.
  wrapper.querySelector('.open-vault-btn').addEventListener('click', () => {
    openVaultManager({ dismissable: true });
  });
  translateDOMTree(wrapper);
  tree.appendChild(wrapper);
}

function updateVaultNameLabel(vaultPath) {
  // Every vault open and close passes here: the sync state is the vault's.
  if (typeof refreshSyncStatus === 'function') refreshSyncStatus();
  const el = $('vault-name-label');
  if (!el) return;
  const parts = String(vaultPath || '').split(/[\\/]/).filter(Boolean);
  const name = parts.length ? parts[parts.length - 1] : '';
  if (name) {
    el.removeAttribute('data-i18n-text');
    el.textContent = name;
  } else {
    el.setAttribute('data-i18n-text', 'vault.no_vault_label');
    el.textContent = typeof I18n !== 'undefined' ? I18n.t('vault.no_vault_label') : 'No vault';
  }
}

// Apply a freshly-opened vault's file tree (from openVault/createVault/
// selectVault) to the UI: tear down the old vault's plugins, swap VAULT, load
// the per-vault config, boot plugins, re-render. Shared by the placeholder,
// the vault manager, and cold-start so the open ceremony lives in one place.
// Run BEFORE the backend open call (open_vault / create_vault / selectVault).
// write_file takes only a vault-relative path and resolves it against the
// window session's CURRENT root, so anything flushed after open_vault returns
// lands in the NEW vault, overwriting its same-named note (and its
// workspace.json with the old layout). Plugins unload here too: an onunload
// saveData after the switch would write into the new vault's .jasper/.
// Mirrors _handleCliOpenVault. `vaultSwitching` makes every save a no-op until
// _applyOpenedVault / _abortVaultSwitch clears it, so a keystroke typed while
// the open is in flight cannot be written into the wrong vault either.
let _vaultSwitchPrepared = false;
// Resolves false (nothing torn down) when a save failed and the user chose to
// keep the unsaved edits; callers then leave the current vault open.
async function _prepareVaultSwitch() {
  // Guarded typeof: listeners.js / main.js load after this file.
  // Pop-outs show the old vault and save through this window: they go first.
  if (typeof closePopouts === 'function' && !(await closePopouts())) return false;
  if (typeof flushAllDebouncedSaves === 'function') await flushAllDebouncedSaves();
  if (typeof _confirmDiscardUnsaved === 'function' && !(await _confirmDiscardUnsaved())) {
    if (typeof reopenPopouts === 'function') reopenPopouts();
    return false;
  }
  state.vaultSwitching = true;
  // Saves started earlier (a debounce that already fired) are not awaited by
  // the flush; they must land before the backend switches vaults.
  if (typeof api.waitForPendingWrites === 'function') await api.waitForPendingWrites();
  _vaultSwitchPrepared = true;
  try { if (typeof _shutdownPlugins === 'function') await _shutdownPlugins(); } catch (e) { console.error('[plugins] shutdown failed:', e); }
  // A plugin may call saveData() in onunload without awaiting it. That write
  // must reach the old vault before the backend opens the next one.
  if (typeof api.waitForPendingWrites === 'function') await api.waitForPendingWrites();
  if (typeof disposeAllWebViewers === 'function') disposeAllWebViewers();
  return true;
}

// The backend kept the old vault (open failed, AlreadyExists, create conflict):
// re-enable saves and bring the old vault's plugins back.
async function _abortVaultSwitch() {
  state.vaultSwitching = false;
  if (!_vaultSwitchPrepared) return;
  _vaultSwitchPrepared = false;
  if (state.vaultOpen && typeof reopenPopouts === 'function') reopenPopouts();
  if (state.vaultOpen && typeof _bootPlugins === 'function') {
    try { await _bootPlugins(); } catch (e) { console.error('[plugins] reboot failed:', e); }
  }
}

// After the backend switched: cancel saves still queued for the OLD vault's
// tabs (vaultSwitching blocked them; they would otherwise fire into the new
// vault once it is cleared). Those tabs are replaced with the new workspace.
function _dropOldVaultSaves() {
  if (typeof dropExternalConflicts === 'function') dropExternalConflicts();
  // Paths of the old vault, which may name other notes in the new one.
  if (typeof clearSidebarViewPins === 'function') clearSidebarViewPins();
  if (typeof resetTreeSelection === 'function') resetTreeSelection();
  if (typeof editorSaveTimers !== 'undefined') { editorSaveTimers.forEach(t => clearTimeout(t)); editorSaveTimers.clear(); }
  if (typeof canvasSaveTimers !== 'undefined') { canvasSaveTimers.forEach(t => clearTimeout(t)); canvasSaveTimers.clear(); }
  _vaultSwitchPrepared = false;
}

async function _applyOpenedVault(nodes, meta) {
  // The outgoing vault was flushed by _prepareVaultSwitch before the backend
  // switched. Do NOT flush here: the backend already points at the new vault.
  // Drop saves queued for the old vault's tabs during the open (vaultSwitching
  // blocked them); those tabs are discarded with the old workspace below.
  _dropOldVaultSaves();
  // Bookmarks are per-vault in-memory paths (data.js) with no cross-vault
  // meaning — clear them so previous-vault paths don't linger after the switch.
  if (state.bookmarks && typeof state.bookmarks.clear === 'function') state.bookmarks.clear();
  if (typeof resetExportState === 'function') resetExportState();
  // Tear down the previous vault's plugins before opening the new one
  // (no-op when none are loaded; mirrors the CLI switch path).
  try { await _shutdownPlugins(); } catch (e) { console.error('[plugins] shutdown failed:', e); }
  if (typeof disposeAllWebViewers === 'function') disposeAllWebViewers();
  if (typeof state !== 'undefined') state.vaultOpen = true;
  let vaultId = meta && meta.id ? meta.id : null;
  let vaultPath = meta && meta.path ? meta.path : '';
  if ((!vaultId || !vaultPath) && window.__TAURI__ && typeof api !== 'undefined' && typeof api.listVaults === 'function') {
    try {
      const vaults = await api.listVaults();
      // Not `open`: that is also true for the vaults of the other windows.
      const active = (vaults || []).find(v => v && v.here);
      if (active) {
        if (!vaultId) vaultId = active.id;
        if (!vaultPath) vaultPath = active.path;
      }
    } catch (_) {}
  }
  if (typeof state !== 'undefined') {
    if (vaultId) state.activeVaultId = vaultId;
    state.activeVaultPath = vaultPath;
  }
  updateVaultNameLabel(vaultPath);
  VAULT = nodes.map(n => toVaultNode(n, null));
  // Load the per-vault config (EH-0015 §2) so appearance/delete-mode controls
  // apply and persist for this session. The new workspace replaces the old
  // vault's tabs here, so saves are safe again afterwards (finally: a failed
  // config load must not leave every save disabled).
  try {
    await _loadAndApplyVaultConfig();
  } finally {
    state.vaultSwitching = false;
  }
  // Boot this vault's plugins (open -> config -> plugins ordering).
  await _bootPlugins(vaultPath);
  renderFileTree();
  if (typeof _runPluginOpeningBehavior === 'function') _runPluginOpeningBehavior();
}

// Shared HTML-entity escaper for untrusted vault text (filenames, frontmatter,
// hotkey ids/chords). Escapes quotes too — callers inject it into double-quoted
// attributes (data-file, data-hk-cmd, etc.), so & < > " ' must all be neutralized
// to prevent attribute-breakout injection. Do not reintroduce a weaker escaper.
function _escapeHtml(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');
}

// ── Auto-reveal: expand folder ancestors of the active file ──
// Called when the auto-reveal toggle is turned on and on every tab switch.
// Walks up from the active file's path, opening every ancestor folder, then
// re-renders the tree so the active file is visible and highlighted.
function _revealActiveFileInTree() {
  const leaf = _activeLeaf();
  if (!leaf) return;
  const activeTab = leaf.tabs.find(t => t.id === leaf.activeTabId);
  if (!activeTab || !activeTab.path) return;
  if (_openTreeFoldersAbove(activeTab.path)) renderFileTree();
}

// Open every ancestor folder of a path. True when one was closed.
function _openTreeFoldersAbove(activePath) {
  let changed = false;
  for (const node of VAULT) {
    if (node.type !== 'folder') continue;
    // A folder is an ancestor if the active path starts with "folderPath/"
    const prefix = node.rel_path + '/';
    if (activePath === node.rel_path || activePath.startsWith(prefix)) {
      if (!node.open) { node.open = true; changed = true; }
    }
  }
  return changed;
}
