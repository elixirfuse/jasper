/* ═══════════════════════════════════════════════════════
   JASPER UI — resize.js
   Split-tree and sidebar resize handlers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Resize handle ─────────────────────────────────────────
function setupResize() {
  const handle = $('resize-handle');
  const panel  = $('left-panel');
  let dragging = false, startX, startW;

  handle.addEventListener('mousedown', e => {
    dragging = true;
    startX = e.clientX;
    startW = panel.offsetWidth;
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
  });

  document.addEventListener('mousemove', e => {
    if (!dragging) return;
    const newW = Math.max(150, Math.min(500, startW + e.clientX - startX));
    panel.style.width = newW + 'px';
  });

  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging = false;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
  });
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
// every live CM6 instance on every mousemove tick.
function setupSplitResize() {
  let dragging = null;

  document.addEventListener('mousedown', e => {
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
    document.body.style.cursor = direction === 'horizontal' ? 'col-resize' : 'row-resize';
    document.body.style.userSelect = 'none';
  });

  document.addEventListener('mousemove', e => {
    if (!dragging) return;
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
  });

  document.addEventListener('mouseup', () => {
    if (!dragging) return;
    dragging = null;
    document.body.style.cursor = '';
    document.body.style.userSelect = '';
    requestSaveWorkspace();
  });
}
