/* ═══════════════════════════════════════════════════════
   JASPER UI — folder_drop.js
   OS drag-and-drop (Finder/Explorer) of files and folders onto
   the file tree. Tauri's native drop event carries absolute paths;
   the backend `import_dropped_path` copies them into the folder
   under the cursor (read-only source, containment-checked writes,
   symlinks/hidden skipped, capped, never overwrites). The backend
   only accepts paths the OS actually delivered in a drop event.
   ═══════════════════════════════════════════════════════ */

'use strict';

if (typeof api !== 'undefined' && !api.importDroppedPath) {
  api.importDroppedPath = function (src, dest) {
    return window.__TAURI__.core.invoke('import_dropped_path', { src, dest })
      .catch(err => { throw _normaliseError(err); });
  };
}

// Vault folder under a CSS-pixel point inside the file tree, or null when the
// point is outside the tree. A file row resolves to its parent folder; empty
// tree space resolves to the vault root ('').
function _dropTargetFolderAt(x, y) {
  const tree = document.getElementById('file-tree');
  if (!tree) return null;
  const r = tree.getBoundingClientRect();
  const panel = tree.closest('.panel-view') || tree;
  const pr = panel.getBoundingClientRect();
  const inside = (b) => x >= b.left && x <= b.right && y >= b.top && y <= b.bottom;
  if (!inside(r) && !inside(pr)) return null;
  const hit = document.elementFromPoint(x, y);
  const row = hit && hit.closest ? hit.closest('#file-tree .file-item') : null;
  if (!row || !row.dataset.relPath) return '';
  const rel = row.dataset.relPath;
  if (row.dataset.kind === 'folder') return rel;
  const slash = rel.lastIndexOf('/');
  return slash > 0 ? rel.slice(0, slash) : '';
}

// Import each dropped path into `dest`; summarize in one toast.
async function importDroppedPaths(paths, dest) {
  let files = 0;
  let skipped = 0;
  const failures = [];
  for (const p of paths || []) {
    try {
      const rep = await api.importDroppedPath(p, dest);
      files += rep.files || 0;
      skipped += (rep.skipped || []).length;
    } catch (err) {
      failures.push((err && (err.message || err.code)) || String(err));
    }
  }
  const target = dest || '/';
  if (failures.length) {
    showToast(I18n.t('drop.failed', { message: failures.join('; ') }));
  } else if (skipped) {
    showToast(I18n.t('drop.partial', { files, skipped, target }));
  } else {
    showToast(I18n.t('drop.done', { files, target }));
  }
  if (typeof reloadVaultTree === 'function') {
    try { await reloadVaultTree(); } catch (_) { /* best-effort refresh */ }
  }
  return { files, skipped, failures };
}

function _onNativeDragDrop(event) {
  const p = event && event.payload;
  if (!p || p.type !== 'drop' || !Array.isArray(p.paths) || !p.paths.length) return;
  // Tauri reports physical pixels relative to the webview; DOM wants CSS px.
  const dpr = window.devicePixelRatio || 1;
  const x = (p.position && p.position.x || 0) / dpr;
  const y = (p.position && p.position.y || 0) / dpr;
  const dest = _dropTargetFolderAt(x, y);
  if (dest === null) return; // not over the file tree: leave it to other handlers
  importDroppedPaths(p.paths, dest);
}

(function _wireNativeDrop() {
  const wv = window.__TAURI__ && window.__TAURI__.webview;
  if (!wv || typeof wv.getCurrentWebview !== 'function') return;
  try {
    Promise.resolve(wv.getCurrentWebview().onDragDropEvent(_onNativeDragDrop))
      .catch(err => console.warn('[folder_drop] onDragDropEvent failed:', err));
  } catch (err) {
    console.warn('[folder_drop] onDragDropEvent unavailable:', err);
  }
})();
