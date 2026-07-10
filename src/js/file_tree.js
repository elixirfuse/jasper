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

  VAULT.forEach((item, index) => {
    if (!isNodeVisible(index)) return;

    const el = document.createElement('div');
    el.className = `file-item depth-${item.depth}`;
    el.style.paddingLeft = `${8 + item.depth * 16}px`;
    el.setAttribute('role', 'treeitem');
    el.setAttribute('tabindex', '0');
    el.setAttribute('aria-selected', 'false');

    if (item.type === 'folder') {
      // Chevron rotates when folder is open.
      const chevronClass = item.open ? 'folder-chevron open' : 'folder-chevron';
      el.innerHTML = `
        <svg class="${chevronClass}" viewBox="0 0 24 24" style="flex-shrink:0;transition:transform 0.15s"><polyline points="9 18 15 12 9 6"/></svg>
        <svg viewBox="0 0 24 24" style="flex-shrink:0"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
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

      el.addEventListener('click', () => {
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
      const relPath = item.rel_path;
      const openName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      const isFile = item.type !== 'folder';
      showContextMenu(e.clientX, e.clientY, [
        ...(isFile ? [
          { label: 'Open in new tab', action: () => openFileInEditor(openName, relPath, null, { newTab: true }) },
          { label: 'Open to the right', action: () => openFileInEditor(openName, relPath, null, { splitDirection: 'horizontal' }) },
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
    <p style="margin:0 0 10px;">No vault open</p>
    <button class="open-vault-btn" type="button">Open vault</button>
  `;
  wrapper.querySelector('.open-vault-btn').addEventListener('click', async () => {
    try {
      const nodes = await api.selectVault();
      if (!nodes) return; // user cancelled
      // Tear down the previous vault's plugins before opening the new one
      // (no-op when none are loaded; mirrors the CLI switch path).
      try { await _shutdownPlugins(); } catch (e) { console.error('[plugins] shutdown failed:', e); }
      VAULT = nodes.map(n => toVaultNode(n, null));
      // Load the per-vault config (EH-0015 §2) so appearance/delete-mode
      // controls apply and persist for this session — without this, this
      // being the only vault-open path besides startup auto-open, every
      // change made after opening a vault this way would silently no-op.
      await _loadAndApplyVaultConfig();
      // Boot this vault's plugins (mirrors cold-start ordering: open ->
      // config -> plugins). _bootPlugins swallows its own errors internally.
      await _bootPlugins();
    } catch (err) {
      console.error('selectVault failed:', err);
    }
    renderFileTree();
  });
  tree.appendChild(wrapper);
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
