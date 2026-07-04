/* ═══════════════════════════════════════════════════════
   JASPER UI — interactions.js
   Viewport interactions (zoom, pan, click, drag, hover) and hit-testing.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Viewport math (world ↔ screen) ────────────────────────
// world = (screen - offset) / scale. Both helpers accept client-space
// coordinates (page-relative from getBoundingClientRect's left/top).
function _worldFromScreen(state, sx, sy) {
  const rect = state.canvas ? state.canvas.getBoundingClientRect() : { left: 0, top: 0 };
  const x = sx - rect.left - state.view.offsetX;
  const y = sy - rect.top - state.view.offsetY;
  const s = state.view.scale || 1;
  return { x: x / s, y: y / s };
}

/// Hit-test `leafId`'s live node set at the given client coordinates. Returns
/// the topmost node (last drawn = topmost) whose circle contains the point, or
/// null. Hit radius is bumped to ≥ 8px so small unlinked notes are still
/// grabbable — matches Obsidian's forgiving click area.
/// Iterates `activeNodes` (not `nodes`) so a folder hidden by the legend
/// filter can't be clicked open — it isn't on screen, so it isn't a target.
/// Exposed (no underscore-prefixed obscurity) so the headless fixture can drive
/// it directly with synthetic coordinates instead of dispatching real events.
function _graphNodeAt(leafId, clientX, clientY) {
  const state = _graphStateFor(leafId);
  if (!state || state.activeNodes.length === 0) return null;
  const { x, y } = _worldFromScreen(state, clientX, clientY);
  // Iterate in reverse so the last-drawn (topmost) node wins a tie.
  for (let i = state.activeNodes.length - 1; i >= 0; i--) {
    const n = state.activeNodes[i];
    const hr = Math.max(n.r, 8);
    const dx = x - n.x, dy = y - n.y;
    if (dx * dx + dy * dy <= hr * hr) return n;
  }
  return null;
}

// ── Interaction handlers ──────────────────────────────────
// All attached in drawGraph against a single AbortController's signal so
// _teardownGraph can drop every listener with one abort() call — no
// per-listener removeEventListener bookkeeping, no orphan handlers leaking
// across tab switches.
function _attachGraphInteractions(leafId, state) {
  // Drop any previous controller (e.g. drawGraph re-invoked without teardown).
  if (state.interactionCtl) { state.interactionCtl.abort(); }
  const ctl = new AbortController();
  state.interactionCtl = ctl;
  const canvas = state.canvas;
  const container = state.container;
  if (!canvas || !container) return;
  const signal = ctl.signal;

  // Pan state. `didDrag` suppresses the click that ends a pan-drag so a
  // panning gesture never opens a note.
  let panning = false;
  let didDrag = false;
  let lastX = 0, lastY = 0;

  canvas.addEventListener('mousedown', (ev) => {
    // Pan on background drag (button 0 with no node under cursor) or middle
    // mouse (button 1) regardless of what's under the cursor.
    const overNode = ev.button === 0 ? _graphNodeAt(leafId, ev.clientX, ev.clientY) : null;
    if (ev.button === 1 || (ev.button === 0 && !overNode)) {
      panning = true;
      didDrag = false;
      lastX = ev.clientX;
      lastY = ev.clientY;
      canvas.style.cursor = 'grabbing';
      ev.preventDefault();
    }
  }, { signal });

  // Pan continuation lives on window (not canvas) so a pan continues even
  // when the cursor leaves the canvas bounds mid-drag, matching native pan
  // feel. Hover/tooltip logic is NOT handled here (see the canvas-scoped
  // mousemove below) so app-wide mouse movement doesn't pay a hit-test cost
  // while this listener is registered.
  window.addEventListener('mousemove', (ev) => {
    if (!panning) return;
    const dx = ev.clientX - lastX;
    const dy = ev.clientY - lastY;
    if (Math.abs(dx) + Math.abs(dy) > 2) didDrag = true;
    state.view.offsetX += dx;
    state.view.offsetY += dy;
    lastX = ev.clientX;
    lastY = ev.clientY;
  }, { signal });

  window.addEventListener('mouseup', () => {
    if (panning) {
      panning = false;
      // Restore a hover-appropriate cursor (will be re-derived on next move).
      canvas.style.cursor = 'grab';
      // If mouseup lands outside the canvas, no click event follows to
      // consume didDrag via the click handler below — clear it a tick later
      // (after any same-gesture click has already fired synchronously) so a
      // later, unrelated click on this canvas isn't spuriously swallowed.
      setTimeout(() => { didDrag = false; }, 0);
    }
  }, { signal });

  // Hover: cursor + tooltip. Scoped to the canvas itself (not window) so the
  // hit-test only runs while the pointer is actually over the graph.
  canvas.addEventListener('mousemove', (ev) => {
    if (panning) return;
    const node = _graphNodeAt(leafId, ev.clientX, ev.clientY);
    canvas.style.cursor = node ? 'pointer' : 'grab';
    if (node) _showGraphTooltip(state, ev.clientX, ev.clientY, node);
    else _hideGraphTooltip(state);
  }, { signal });

  canvas.addEventListener('click', (ev) => {
    // Suppress the click that ends a pan-drag.
    if (didDrag) { didDrag = false; return; }
    const node = _graphNodeAt(leafId, ev.clientX, ev.clientY);
    if (!node) return;
    // openFileInEditor is defined in views.js (loaded before graph.js). The
    // `typeof` guard keeps headless fixtures that don't load views.js from
    // throwing — they stub openFileInEditor themselves when testing this path.
    if (typeof openFileInEditor === 'function') {
      openFileInEditor(node.name, node.path);
    }
  }, { signal });

  canvas.addEventListener('wheel', (ev) => {
    ev.preventDefault();
    const rect = canvas.getBoundingClientRect();
    // Cursor position in canvas-local screen coords (pre-zoom).
    const cx = ev.clientX - rect.left;
    const cy = ev.clientY - rect.top;
    // Zoom factor: wheel up (deltaY < 0) zooms in.
    const factor = ev.deltaY < 0 ? 1.1 : 1 / 1.1;
    const newScale = Math.max(0.2, Math.min(4, state.view.scale * factor));
    // Keep the world point under the cursor fixed: solve the offset so that
    // (cx - offsetX') / newScale == (cx - offsetX) / oldScale, same for Y.
    const oldScale = state.view.scale;
    state.view.offsetX = cx - (cx - state.view.offsetX) * (newScale / oldScale);
    state.view.offsetY = cy - (cy - state.view.offsetY) * (newScale / oldScale);
    state.view.scale = newScale;
  }, { signal, passive: false });

  canvas.addEventListener('mouseleave', () => {
    _hideGraphTooltip(state);
    if (!panning) canvas.style.cursor = '';
  }, { signal });
}
