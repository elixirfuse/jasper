/* ═══════════════════════════════════════════════════════
   JASPER UI — events_tab_drag.js
   Tab drag-to-reorder state and events.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Tab drag-to-reorder state ───────────────────────────
// The tab currently being dragged: { tabId, fromLeafId }. Null when idle.
let _dragTab = null;

// Insertion index (0..N) within a tab-bar for a pointer at clientX: the index
// of the first tab whose horizontal midpoint is right of the pointer, else N.
// Pure (DOM-measuring) so it can be unit-tested against synthetic rects.
function _dropIndex(barEl, clientX) {
  const tabs = barEl.querySelectorAll('.tab');
  for (let i = 0; i < tabs.length; i++) {
    const r = tabs[i].getBoundingClientRect();
    if (clientX < r.left + r.width / 2) return i;
  }
  return tabs.length;
}

function _clearTabDropMarkers() {
  document.querySelectorAll('.tab-drop-before').forEach(t => t.classList.remove('tab-drop-before'));
}

function bindTabDragEvents() {
  document.addEventListener('dragstart', e => {
    const t = e.target.closest && e.target.closest('.tab');
    if (!t) return;
    const leafEl = t.closest('.workspace-leaf');
    const fromLeafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    _dragTab = { tabId: t.dataset.tab, fromLeafId };
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData('text/plain', t.dataset.tab);
    t.classList.add('tab-dragging');
  });

  document.addEventListener('dragover', e => {
    if (!_dragTab) return;
    const bar = e.target.closest('[data-role="tab-bar"]');
    const leafEl = e.target.closest('.workspace-leaf');
    if (!bar && !leafEl) return; // not a valid drop zone
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    _clearTabDropMarkers();
    if (bar) {
      const idx = _dropIndex(bar, e.clientX);
      const tabs = bar.querySelectorAll('.tab');
      if (idx < tabs.length) tabs[idx].classList.add('tab-drop-before');
    }
  });

  document.addEventListener('drop', e => {
    if (!_dragTab) return;
    const bar = e.target.closest('[data-role="tab-bar"]');
    const leafEl = e.target.closest('.workspace-leaf');
    if (!bar && !leafEl) { _clearTabDropMarkers(); return; }
    e.preventDefault();
    const { tabId, fromLeafId } = _dragTab;
    const toLeafId = leafEl ? leafEl.dataset.leafId : _activeLeaf().id;
    const toLeaf = findNodeById(state.workspace.root, toLeafId);
    if (!toLeaf) { _clearTabDropMarkers(); return; }
    const toIndex = bar ? _dropIndex(bar, e.clientX) : toLeaf.tabs.length;

    if (toLeafId === fromLeafId) {
      reorderTabInLeaf(state.workspace, toLeafId, tabId, toIndex);
      renderTabs(toLeafId);
      renderEditorForActiveTab(toLeafId);
    } else {
      moveTabToLeaf(state.workspace, tabId, fromLeafId, toLeafId, toIndex);
      // Moving the last tab out of the source collapses it (tree-shape change);
      // _afterTreeMutation renders the source or does a full rebuild if it
      // vanished (which also re-renders the destination).
      const sourceGone = !findNodeById(state.workspace.root, fromLeafId);
      _afterTreeMutation(fromLeafId);
      if (!sourceGone) {
        renderTabs(toLeafId);
        renderEditorForActiveTab(toLeafId);
      }
    }
    state.workspace.activeLeafId = toLeafId;
    _clearTabDropMarkers();
    requestSaveWorkspace();
  });

  document.addEventListener('dragend', () => {
    document.querySelectorAll('.tab-dragging').forEach(t => t.classList.remove('tab-dragging'));
    _clearTabDropMarkers();
    _dragTab = null;
  });
}
