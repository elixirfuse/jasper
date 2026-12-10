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

function renderFileTree() {
  const tree = $('file-tree');
  if (!tree) return;
  tree.innerHTML = '';

  if (VAULT.length === 0) {
    // No vault selected — placeholder rendered by bite 3 (renderFileTreePlaceholder).
    renderFileTreePlaceholder(tree);
    return;
  }

  // Active filter: show exactly the matched set (collapse state ignored).
  const filterSet = _treeFilterVisibleSet();
  if (filterSet && filterSet.size === 0) {
    tree.innerHTML = `<div class="empty-state" data-i18n-text="generic.no_matching">${_escapeHtml(I18n.t('generic.no_matching'))}</div>`;
    return;
  }

  VAULT.forEach((item, index) => {
    if (filterSet ? !filterSet.has(index) : !isNodeVisible(index)) return;

    const el = document.createElement('div');
    el.className = `file-item depth-${item.depth}`;
    // Logical property so tree indentation flips with dir="rtl".
    el.style.paddingInlineStart = `${8 + item.depth * 16}px`;
    el.setAttribute('role', 'treeitem');
    el.setAttribute('tabindex', '0');
    el.setAttribute('aria-selected', 'false');
    // Drop-target resolution (folder_drop.js) + multi-select (note_merge.js).
    el.dataset.relPath = item.rel_path;
    el.dataset.kind = item.type;
    if (typeof _treeIsSelected === 'function' && _treeIsSelected(item.rel_path)) el.classList.add('selected');

    if (item.type === 'folder') {
      // Chevron rotates when folder is open.
      const chevronClass = (item.open || filterSet) ? 'folder-chevron open' : 'folder-chevron';
      el.innerHTML = `
        <svg class="${chevronClass}" viewBox="0 0 24 24"><polyline points="9 18 15 12 9 6"/></svg>
        <svg viewBox="0 0 24 24"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
        <span>${_escapeHtml(item.name)}</span>
      `;
      el.addEventListener('click', () => {
        $$('.file-item').forEach(e => {
          e.classList.remove('active');
          e.setAttribute('aria-selected', 'false');
        });
        el.classList.add('active');
        el.setAttribute('aria-selected', 'true');
        // Toggle the open flag and re-render so children appear/disappear.
        item.open = !item.open;
        renderFileTree();
      });
    } else {
      const icon = item.name.endsWith('.canvas')
        ? `<svg viewBox="0 0 24 24"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
        : `<svg viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
      const displayName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      el.innerHTML = `${icon}<span>${_escapeHtml(displayName)}</span>`;

      el.addEventListener('click', (ev) => {
        // Cmd/Ctrl-click / Shift-click build a multi-selection instead of
        // opening (note_merge.js).
        if (typeof _treeSelectClick === 'function' && _treeSelectClick(ev, item)) return;
        $$('.file-item').forEach(e => {
          e.classList.remove('active');
          e.setAttribute('aria-selected', 'false');
        });
        el.classList.add('active');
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
      showContextMenu(e.clientX, e.clientY, [
        ...mergeItems,
        ...singleMergeItem,
        ...(isFile ? [
          { label: 'Open in new tab', action: () => openFileInEditor(openName, relPath, null, { newTab: true }) },
          { label: 'Open to the right', action: () => openFileInEditor(openName, relPath, null, { splitDirection: 'horizontal' }) },
          ...(typeof isPublishEnabled === 'function' && isPublishEnabled() ? [
            { label: I18n.t('publish.action_publish_file'), action: () => publishCurrentFile(relPath) },
          ] : []),
          null,
        ] : []),
        { label: 'Copy path' },
        { label: 'Copy vault relative path' },
        null,
        {
          label: 'Rename',
          action: () => startRename(item, relPath, el),
        },
        {
          label: 'Delete',
          danger: true,
          action: () => api.deleteEntryConfirmed(relPath)
            .then(ok => { if (ok) reloadVaultTree(); })
            .catch(err => showToast(`Delete failed: ${err.message || err.code}`)),
        },
        null,
        { label: 'Reveal in Finder' },
      ]);
    });

    tree.appendChild(el);
  });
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

document.addEventListener('input', e => {
  if (e.target && e.target.id === 'file-tree-filter') setFileTreeFilter(e.target.value);
});
document.addEventListener('keydown', e => {
  if (e.key === 'Escape' && e.target && e.target.id === 'file-tree-filter' && e.target.value) {
    e.target.value = '';
    setFileTreeFilter('');
  }
});

// ── Rename with [[wikilink]] rewriting (EH-0019) ─────────
// Prompt for a new name, rename on the backend (which also rewrites any
// [[wikilinks]] pointing at the old name across the vault), refresh the tree,
// and toast how many links were updated.
async function startRename(item, relPath, el) {
  const isFolder = item.type === 'folder';
  const hasExt = /\.[^/]+$/.test(relPath);
  // Strip the extension for the editable prompt value (matches Obsidian UX).
  const current = hasExt ? relPath.replace(/\.[^/]+$/, '') : relPath;
  const newName = window.prompt('New name:', current);
  if (newName == null || newName.trim() === '' || newName.trim() === current) return;

  // Re-attach the original extension for files (folders have none).
  let newRel = newName.trim();
  if (!isFolder && hasExt) {
    const ext = relPath.match(/\.[^/]+$/)[0];
    if (!newRel.toLowerCase().endsWith(ext.toLowerCase())) newRel += ext;
  }

  if (!window.__TAURI__) return; // headless: no backend
  try {
    const res = await api.renameEntry(relPath, newRel, true);
    if (res.links_rewritten > 0) {
      showToast(`Renamed and updated ${res.links_rewritten} link${res.links_rewritten !== 1 ? 's' : ''}.`);
    } else {
      showToast('Renamed.');
    }
    // Refresh the tree from the backend (paths/links may have changed).
    const nodes = await api.readVaultTree();
    const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
    VAULT = nodes.map(n => toVaultNode(n, openFolders));
    renderFileTree();
    updateBacklinkCount();
    renderPropertiesPanel();
  } catch (err) {
    showToast(`Rename failed: ${err.message || err.code}`);
  }
}

// ── No-vault placeholder ─────────────────────────────────
function renderFileTreePlaceholder(tree) {
  const wrapper = document.createElement('div');
  wrapper.className = 'file-tree-empty';
  wrapper.innerHTML = `
    <p data-i18n-text="vault.none_open">No vault open</p>
    <button class="open-vault-btn" type="button" data-i18n-text="vault.manage">Manage vaults</button>
  `;
  // Route through the vault manager (list/create/open) rather than the raw
  // folder picker — it's the single entry point for every vault action now.
  wrapper.querySelector('.open-vault-btn').addEventListener('click', () => {
    openVaultManager({ dismissable: false });
  });
  translateDOMTree(wrapper);
  tree.appendChild(wrapper);
}

// Apply a freshly-opened vault's file tree (from openVault/createVault/
// selectVault) to the UI: tear down the old vault's plugins, swap VAULT, load
// the per-vault config, boot plugins, re-render. Shared by the placeholder,
// the vault manager, and cold-start so the open ceremony lives in one place.
async function _applyOpenedVault(nodes) {
  // Flush every pending debounced write against the OUTGOING vault before the
  // VAULT swap below — otherwise a rebind / layout change / sub-500ms edit made
  // just before switching is dropped, or worse, flushed after the switch when
  // the backend's active_hotkeys/active_vault_config already point at the new
  // vault (misdirected write). The CLI switch path (_handleCliOpenVault) does
  // the same; this is the choke point for every UI open (vault manager, folder
  // picker, create). Guarded typeof: listeners.js loads after this file.
  if (typeof flushAllDebouncedSaves === 'function') await flushAllDebouncedSaves();
  // Bookmarks are per-vault in-memory paths (data.js) with no cross-vault
  // meaning — clear them so previous-vault paths don't linger after the switch.
  if (state.bookmarks && typeof state.bookmarks.clear === 'function') state.bookmarks.clear();
  // Tear down the previous vault's plugins before opening the new one
  // (no-op when none are loaded; mirrors the CLI switch path).
  try { await _shutdownPlugins(); } catch (e) { console.error('[plugins] shutdown failed:', e); }
  if (typeof disposeAllWebViewers === 'function') disposeAllWebViewers();
  VAULT = nodes.map(n => toVaultNode(n, null));
  // Load the per-vault config (EH-0015 §2) so appearance/delete-mode controls
  // apply and persist for this session.
  await _loadAndApplyVaultConfig();
  // Boot this vault's plugins (open -> config -> plugins ordering).
  await _bootPlugins();
  renderFileTree();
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
  const activePath = activeTab.path;

  // Open every ancestor folder of the active path.
  let changed = false;
  for (const node of VAULT) {
    if (node.type !== 'folder') continue;
    // A folder is an ancestor if the active path starts with "folderPath/"
    const prefix = node.rel_path + '/';
    if (activePath === node.rel_path || activePath.startsWith(prefix)) {
      if (!node.open) { node.open = true; changed = true; }
    }
  }
  if (changed) renderFileTree();
}
