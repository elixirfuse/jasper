/* ═══════════════════════════════════════════════════════
   JASPER UI — interactions.js
   Viewport interactions (zoom, pan, click, drag, hover) and hit-testing.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Viewport math (world ↔ screen) ────────────────────────
// Delegates to _Camera (canvas/camera.js), the shared helper.
function _worldFromScreen(state, sx, sy) {
  return _Camera.worldFromScreen(state.view, state.canvas, sx, sy);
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
  let activePointerId = null;
  let didDrag = false;
  let lastX = 0, lastY = 0;

  const startPan = (ev, pointerId) => {
    if (panning) return;
    // Pan on background drag (button 0 with no node under cursor) or middle
    // mouse (button 1) regardless of what's under the cursor.
    const overNode = ev.button === 0 ? _graphNodeAt(leafId, ev.clientX, ev.clientY) : null;
    if (ev.button === 1 || (ev.button === 0 && !overNode)) {
      panning = true;
      activePointerId = pointerId;
      didDrag = false;
      lastX = ev.clientX;
      lastY = ev.clientY;
      canvas.style.cursor = 'grabbing';
      if (pointerId != null) {
        try { canvas.setPointerCapture(pointerId); } catch (_) {}
      }
      ev.preventDefault();
    }
  };
  const movePan = (ev, pointerId) => {
    if (!panning || activePointerId !== pointerId) return;
    const dx = ev.clientX - lastX;
    const dy = ev.clientY - lastY;
    if (Math.abs(dx) + Math.abs(dy) > 2) didDrag = true;
    state.autoFit = false; // the user owns the camera now (graph.js fit)
    state.view.offsetX += dx;
    state.view.offsetY += dy;
    lastX = ev.clientX;
    lastY = ev.clientY;
    _kickGraph(state);
  };
  const endPan = (pointerId, cancelled) => {
    if (!panning) return;
    if (pointerId != null && activePointerId != null && pointerId !== activePointerId) return;
    const pid = activePointerId;
    panning = false;
    activePointerId = null;
    if (pid != null) {
      try { canvas.releasePointerCapture(pid); } catch (_) {}
    }
    canvas.style.cursor = 'grab';
    if (cancelled) {
      didDrag = false;
    } else {
      // If pointerup lands outside the canvas, clear didDrag on the next tick
      // so a later unrelated click isn't swallowed.
      setTimeout(() => { didDrag = false; }, 0);
    }
  };

  canvas.addEventListener('pointerdown', (ev) => startPan(ev, ev.pointerId), { signal });
  window.addEventListener('pointermove', (ev) => movePan(ev, ev.pointerId), { signal });
  window.addEventListener('pointerup', (ev) => endPan(ev.pointerId, false), { signal });
  window.addEventListener('pointercancel', (ev) => endPan(ev.pointerId, true), { signal });
  canvas.addEventListener('lostpointercapture', (ev) => endPan(ev.pointerId, true), { signal });
  window.addEventListener('blur', () => endPan(null, true), { signal });

  // Synthetic MouseEvent fallback (headless tests without PointerEvent)
  canvas.addEventListener('mousedown', (ev) => startPan(ev, null), { signal });
  window.addEventListener('mousemove', (ev) => { if (panning && activePointerId === null) movePan(ev, null); }, { signal });
  window.addEventListener('mouseup', () => { if (panning && activePointerId === null) endPan(null, false); }, { signal });

  // Hover: cursor + tooltip. Scoped to the canvas itself (not window) so the
  // hit-test only runs while the pointer is actually over the graph.
  canvas.addEventListener('mousemove', (ev) => {
    if (panning) return;
    const node = _graphNodeAt(leafId, ev.clientX, ev.clientY);
    canvas.style.cursor = node ? 'pointer' : 'grab';
    if (node) _showGraphTooltip(state, ev.clientX, ev.clientY, node);
    else _hideGraphTooltip(state);
    _kickGraph(state);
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
    state.autoFit = false; // the user owns the camera now (graph.js fit)
    _Camera.applyWheelZoom(state.view, canvas, ev);
    _kickGraph(state);
  }, { signal, passive: false });

  canvas.addEventListener('mouseleave', () => {
    _hideGraphTooltip(state);
    if (!panning) canvas.style.cursor = '';
  }, { signal });
}
