/* ═══════════════════════════════════════════════════════
   JASPER UI — events_inline_title.js
   Inline title rename handling.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Commit an inline-title edit: rename the active tab's backing file to the
// typed name. Only path-backed markdown tabs rename (pathless Welcome/empty
// titles are inert). Reverts the DOM text on no-op, cancel, or failure.
async function _commitInlineTitleRename(el) {
  const leafEl = el.closest('.workspace-leaf');
  const leafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (!tab || tab.path == null || tab.type !== 'md') return;

  const cancelled = el.dataset.revert === '1';
  delete el.dataset.revert;
  const typed = el.textContent.replace(/[\r\n\t]+/g, ' ').trim();
  if (cancelled || !typed || typed === tab.title) { el.textContent = tab.title; return; }

  const oldRel = tab.path;
  const ext = (oldRel.match(/\.[^/.]+$/) || ['.md'])[0];
  let base = typed;
  if (base.toLowerCase().endsWith(ext.toLowerCase())) base = base.slice(0, -ext.length);
  const slash = oldRel.lastIndexOf('/');
  const dir = slash >= 0 ? oldRel.slice(0, slash + 1) : '';
  const newRel = dir + base + ext;
  if (!base || newRel === oldRel) { el.textContent = tab.title; return; }

  if (!window.__TAURI__) { // headless: reflect locally, no backend
    tab.title = base; tab.path = newRel; el.textContent = base; renderTabs(leafId);
    return;
  }
  // The pane may show another note by the time the rename is done, and `el` is
  // that note's title then: a name left in it would rename that note too.
  const showTitle = (text) => {
    if (leaf.activeTabId === tab.id && el.isConnected) el.textContent = text;
  };
  try {
    const updateLinks = typeof _shouldUpdateLinksOnRename === 'function'
      ? await _shouldUpdateLinksOnRename(oldRel, newRel, false) : true;
    // Also re-points this note's tabs in other panes, and holds their saves
    // while the rename runs (see _renameWithOpenTabs in file_tree.js).
    const res = await _renameWithOpenTabs(oldRel, newRel,
      () => api.renameEntry(oldRel, newRel, updateLinks));
    tab.title = base;
    tab.path = (res && res.new_rel) || newRel;
    showTitle(base);
    if (res && res.link_rewrite_error) {
      showToast(I18n.t('toast.rename_link_error', { reason: res.link_rewrite_error }));
    } else if (res && res.links_rewritten > 0) {
      showToast(I18n.t('toast.rename_updated_links', { count: res.links_rewritten }));
    }
    // Refresh the tree from the backend (paths/links changed), then the tabs.
    const nodes = await api.readVaultTree();
    const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
    VAULT = nodes.map(n => toVaultNode(n, openFolders));
    renderFileTree();
    renderTabs(leafId);
    requestSaveWorkspace();
  } catch (err) {
    showToast(I18n.t('toast.rename_failed', { reason: err.message || err.code }));
    showTitle(tab.title); // revert
  }
}

function bindInlineTitleEvents() {
  // ── Inline title rename (Obsidian-style). The h1.inline-title is
  // contenteditable; Enter or blur commits the edit and renames the backing
  // file. focusout (not blur) is used because blur doesn't bubble to document.
  document.addEventListener('keydown', e => {
    const el = e.target.closest && e.target.closest('[data-role="inline-title"]');
    if (!el) return;
    if (e.key === 'Enter') { e.preventDefault(); el.blur(); }
    else if (e.key === 'Escape') { e.preventDefault(); el.dataset.revert = '1'; el.blur(); }
  });
  document.addEventListener('focusout', e => {
    const el = e.target.closest && e.target.closest('[data-role="inline-title"]');
    if (el) _commitInlineTitleRename(el);
  });
}
