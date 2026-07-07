/* ═══════════════════════════════════════════════════════
   JASPER UI — tooltip.js
   Tooltip creation, display, and positioning for the graph view.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Lazily create the single .graph-tooltip div inside this leaf's graph
// container. Reused across moves; hidden when the cursor leaves a node.
// Classed `tooltip graph-tooltip` so it inherits the shared tooltip chrome
// (border, radius, padding, color, pointer-events, hidden toggle) from
// components.css's `.tooltip` rule instead of restating it.
function _ensureGraphTooltip(state) {
  if (state.tooltip && state.tooltip.isConnected) return state.tooltip;
  const tip = document.createElement('div');
  tip.className = 'tooltip graph-tooltip hidden';
  // pointer-events:none is set in CSS too; restated here so the tooltip can
  // never intercept a click even if the stylesheet hasn't loaded.
  tip.style.pointerEvents = 'none';
  state.container.appendChild(tip);
  state.tooltip = tip;
  return tip;
}

function _showGraphTooltip(state, clientX, clientY, node) {
  if (!state.container) return;
  const tip = _ensureGraphTooltip(state);
  // Two-line tooltip: note name on top, the active bucket on the second line
  // so the coloring is legible at a glance (the canvas swatch alone isn't
  // enough to tell `Notes/Welcome` from a hypothetical `Daily/Welcome`, or
  // `#todo` from `#project`). In tag mode a tagged node shows its tag; a
  // tagless node falls back to its folder label so the folder-fallback color
  // is legible too. `(orphan)` still annotates unlinked notes.
  const bucketLabel = state.colorMode === 'tag' && node.tag
    ? _tagLabel(node.tag)
    : _folderLabel(node.folder);
  const nameLine = node.degree > 0 ? node.name : (node.name + ' (orphan)');
  tip.textContent = nameLine + '\n' + bucketLabel;
  const cRect = state.container.getBoundingClientRect();
  // Position relative to the container; clamp inside its bounds.
  let left = clientX - cRect.left + 12;
  let top  = clientY - cRect.top  + 12;
  // Rough tooltip size estimate to keep it on-screen. Two lines tall now, so
  // the height estimate grows accordingly.
  const estW = tip.offsetWidth || 120;
  const estH = tip.offsetHeight || 36;
  if (left + estW > cRect.width)  left = cRect.width  - estW - 4;
  if (top  + estH > cRect.height) top  = cRect.height - estH - 4;
  left = Math.max(4, left);
  top  = Math.max(4, top);
  tip.style.left = left + 'px';
  tip.style.top  = top + 'px';
  tip.classList.remove('hidden');
}

function _hideGraphTooltip(state) {
  if (state.tooltip) state.tooltip.classList.add('hidden');
}
