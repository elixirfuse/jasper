/* ═══════════════════════════════════════════════════════
   JASPER UI — resize.js
   Split-tree and sidebar resize handlers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Resize handle ─────────────────────────────────────────
// Wires BOTH sidebar resize handles (left and right). Each handle sits between
// the editor area and its side panel; the drag math differs by side — a left
// handle grows the panel when dragged right (e.clientX − startX positive),
// a right handle grows it when dragged left (startX − e.clientX positive).
// Both share one mousedown/mousemove/mouseup lifecycle and the same 150/500
// px clamp. `data-side` on the handle element is the source of truth the
// generalization keys on; the panel id is derived from it.
function setupResize() {
  _setupSidebarResize('resize-handle', 'left-panel', 'left');
  _setupSidebarResize('right-resize-handle', 'right-panel', 'right');
}

// Per-side sidebar resize wiring. `side` ∈ {'left','right'} controls the sign
// of the delta. Guarded so a headless fixture that renders only #left-panel
// (or neither) doesn't throw on the missing element.
function _setupSidebarResize(handleId, panelId, side) {
  const handle = $(handleId);
  const panel  = $(panelId);
  if (!handle || !panel) return;
  let dragging = false, activePointerId = null, startX = 0, startW = 0;

  const start = (clientX, pointerId) => {
    dragging = true;
    activePointerId = pointerId;
    startX = clientX;
    startW = panel.offsetWidth;
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    if (pointerId != null) {
      try { handle.setPointerCapture(pointerId); } catch (_) {}
    }
  };
  const move = (clientX, pointerId) => {
    if (!dragging || activePointerId !== pointerId) return;
    // Left handle: drag right → grow. Right handle: drag left → grow.
    const delta = side === 'left' ? (clientX - startX) : (startX - clientX);
    panel.style.width = Math.max(150, Math.min(500, startW + delta)) + 'px';
  };
  const finish = (pointerId) => {
    if (!dragging) return;
    if (pointerId != null && activePointerId != null && pointerId !== activePointerId) return;
    const pid = activePointerId;
    dragging = false;
    activePointerId = null;
    if (pid != null) {
      try { handle.releasePointerCapture(pid); } catch (_) {}
    }
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    // Once, at the end of the drag: plugins re-measure on workspace 'resize'.
    window.__pluginApp?.workspace?.trigger?.('resize');
  };

  handle.addEventListener('pointerdown', e => {
    if (dragging || (e.pointerType === 'mouse' && e.button !== 0)) return;
    start(e.clientX, e.pointerId);
  });
  document.addEventListener('pointermove', e => move(e.clientX, e.pointerId));
  document.addEventListener('pointerup', e => finish(e.pointerId));
  document.addEventListener('pointercancel', e => finish(e.pointerId));
  handle.addEventListener('lostpointercapture', e => finish(e.pointerId));
  window.addEventListener('blur', () => finish(null));

  // Synthetic MouseEvent fallback (headless tests without PointerEvent)
  handle.addEventListener('mousedown', e => {
    if (dragging || e.button !== 0) return;
    start(e.clientX, null);
  });
  document.addEventListener('mousemove', e => { if (dragging && activePointerId === null) move(e.clientX, null); });
  document.addEventListener('mouseup', () => { if (dragging && activePointerId === null) finish(null); });
}

// ── Split-tree resize handles (EH-0013) ──────────────────
// Separate, generic drag system for .workspace-split-handle elements (unlike
// setupResize() above, one fixed handle/one fixed panel) — a handle can sit
// between any two siblings of any .workspace-split, so it resolves the split
// node + its two neighboring panes from data-split-id/data-index at drag
// start. Percentage-based (not px): the child count of a split changes over
// the tree's lifetime, so a size is only ever meaningful as a share of its
// container. Sizes are mutated directly on state.workspace's tree during the
// drag, but the DOM is patched directly too (flex-basis on just the two
// affected panes) — never via renderWorkspaceTree(), which would tear down
// every live CM6 instance on every move tick.
function setupSplitResize() {
  let dragging = null;

  const start = (e, pointerId) => {
    if (dragging) return;
    const handle = e.target.closest('.workspace-split-handle');
    if (!handle) return;
    const splitNode = findNodeById(state.workspace.root, handle.dataset.splitId);
    if (!splitNode || splitNode.kind !== 'split') return;
    const index = parseInt(handle.dataset.index, 10);
    const containerEl = handle.parentElement;
    const paneEls = Array.from(containerEl.children)
      .filter(el => el.classList.contains('workspace-leaf') || el.classList.contains('workspace-split'));
    const direction = splitNode.direction;
    const rect = containerEl.getBoundingClientRect();
    dragging = {
      handle,
      pointerId,
      splitNode,
      index,
      direction,
      extent: direction === 'horizontal' ? rect.width : rect.height,
      startPos: direction === 'horizontal' ? e.clientX : e.clientY,
      startSizeA: splitNode.sizes[index],
      total: splitNode.sizes[index] + splitNode.sizes[index + 1],
      elA: paneEls[index],
      elB: paneEls[index + 1],
    };
    if (pointerId != null) {
      try { handle.setPointerCapture(pointerId); } catch (_) {}
    }
    document.body.style.cursor = direction === 'horizontal' ? 'col-resize' : 'row-resize';
    document.body.style.userSelect = 'none';
  };
  const move = (e, pointerId) => {
    if (!dragging || dragging.pointerId !== pointerId || !dragging.extent) return;
    const pos = dragging.direction === 'horizontal' ? e.clientX : e.clientY;
    const deltaPercent = ((pos - dragging.startPos) / dragging.extent) * 100;
    // Always computed from the drag's fixed starting size (not the running
    // value), so repeated small moves never accumulate rounding drift.
    const sizeA = Math.max(
      MIN_PANE_PERCENT,
      Math.min(dragging.total - MIN_PANE_PERCENT, dragging.startSizeA + deltaPercent)
    );
    const sizeB = dragging.total - sizeA;
    dragging.splitNode.sizes[dragging.index] = sizeA;
    dragging.splitNode.sizes[dragging.index + 1] = sizeB;
    dragging.elA.style.flexBasis = sizeA + '%';
    dragging.elB.style.flexBasis = sizeB + '%';
  };
  const finish = (pointerId) => {
    if (!dragging) return;
    if (pointerId != null && dragging.pointerId != null && pointerId !== dragging.pointerId) return;
    const { handle, pointerId: pid } = dragging;
    dragging = null;
    if (pid != null) {
      try { handle.releasePointerCapture(pid); } catch (_) {}
    }
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    requestSaveWorkspace();
    window.__pluginApp?.workspace?.trigger?.('resize');
  };

  document.addEventListener('pointerdown', e => {
    if (e.pointerType === 'mouse' && e.button !== 0) return;
    start(e, e.pointerId);
  });
  document.addEventListener('pointermove', e => move(e, e.pointerId));
  document.addEventListener('pointerup', e => finish(e.pointerId));
  document.addEventListener('pointercancel', e => finish(e.pointerId));
  document.addEventListener('lostpointercapture', e => finish(e.pointerId));
  window.addEventListener('blur', () => finish(null));

  // Synthetic MouseEvent fallback (headless tests without PointerEvent)
  document.addEventListener('mousedown', e => {
    if (dragging || e.button !== 0) return;
    start(e, null);
  });
  document.addEventListener('mousemove', e => { if (dragging && dragging.pointerId === null) move(e, null); });
  document.addEventListener('mouseup', () => { if (dragging && dragging.pointerId === null) finish(null); });
}
