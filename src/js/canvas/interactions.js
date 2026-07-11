/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/interactions.js
   Canvas node hit-testing, node drag, multi-select, and resize via
   the shared _Camera helper (canvas/camera.js) for zoom/pan.

   Attached per-leaf via _attachCanvasInteractions(); the AbortController
   pattern drops all listeners on teardown.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Attach pan/zoom + node-drag/resize listeners for one leaf's canvas.
// `state` is a canvas.js CANVAS_STATE entry; `redraw` is drawCanvasScene.
function _attachCanvasInteractions(leafId, state, redraw) {
  if (state.interactionCtl) state.interactionCtl.abort();
  const ctl = new AbortController();
  state.interactionCtl = ctl;
  const canvas = state.canvas;
  if (!canvas) return;
  const signal = ctl.signal;

  // Drag state: null when idle, { node, startX, startY, origX, origY } when
  // dragging a single node, { nodeIds: Set, startX, startY, origPositions: Map }
  // when dragging a multi-selection.
  let drag = null;
  let didDrag = false;

  // ── Hit test ─────────────────────────────────────────────────
  // Returns the topmost node at the given client coordinates, or null.
  function _nodeAt(clientX, clientY) {
    const { x, y } = _Camera.worldFromScreen(state.view, canvas, clientX, clientY);
    // Nodes live at state.model.nodes (canvas.js _ensureCanvasState/drawCanvasScene);
    // falling back to [] keeps hit-testing a safe no-op if state.model is absent.
    const nodes = (state.model && state.model.nodes) || [];
    // Iterate in reverse so the last-drawn (topmost) wins.
    for (let i = nodes.length - 1; i >= 0; i--) {
      const n = nodes[i];
      const w = n.width || 250, h = n.height || 60;
      if (x >= n.x && x <= n.x + w && y >= n.y && y <= n.y + h) return n;
    }
    return null;
  }

  // Returns true if the given canvas-relative point is inside a resize
  // handle zone on a node (bottom-right 12px corner).
  function _resizeHandleAt(node, canvasX, canvasY) {
    if (!node) return false;
    const w = node.width || 250, h = node.height || 60;
    const rx = node.x + w - 12, ry = node.y + h - 12;
    return canvasX >= rx && canvasX <= rx + 12 && canvasY >= ry && canvasY <= ry + 12;
  }

  // ── Pointer events ───────────────────────────────────────────

  canvas.addEventListener('mousedown', (ev) => {
    const node = (ev.button === 0) ? _nodeAt(ev.clientX, ev.clientY) : null;
    const world = _Camera.worldFromScreen(state.view, canvas, ev.clientX, ev.clientY);

    // Capture the pre-mutation state for undo, but DON'T push it yet — only a
    // gesture that actually moves/resizes (didDrag at mouseup) is a mutation.
    // A bare click/pan must not pollute the undo stack.
    const preSnapshot = (typeof _canvasCaptureSnapshot === 'function') ? _canvasCaptureSnapshot(state) : null;

    if (node && _resizeHandleAt(node, world.x, world.y)) {
      // Resize handle drag.
      drag = { kind: 'resize', node, startX: ev.clientX, startY: ev.clientY, origW: node.width || 250, origH: node.height || 60, pre: preSnapshot };
      didDrag = false;
      canvas.style.cursor = 'nwse-resize';
      ev.preventDefault();
      ev.stopPropagation();
      return;
    }

    if (node) {
      // Node drag. If the node is already in the selection, drag all
      // selected nodes; otherwise start a single-node drag.
      const sel = state._selection;
      if (sel && sel.has(node)) {
        drag = { kind: 'multi', nodeIds: new Set(sel), origPositions: new Map(), pre: preSnapshot };
        for (const n of sel) drag.origPositions.set(n, { x: n.x, y: n.y });
      } else {
        // Start fresh single-node selection + drag.
        state._selection = new Set([node]);
        drag = { kind: 'single', node, origX: node.x, origY: node.y, pre: preSnapshot };
      }
      drag.startX = ev.clientX;
      drag.startY = ev.clientY;
      didDrag = false;
      canvas.style.cursor = 'move';
      ev.preventDefault();
      return;
    }

    // Click on empty space: clear selection, start pan.
    state._selection = null;
    drag = { kind: 'pan', startX: ev.clientX, startY: ev.clientY,
             origOffX: state.view.offsetX, origOffY: state.view.offsetY };
    didDrag = false;
    canvas.style.cursor = 'grabbing';
    ev.preventDefault();
  }, { signal });

  window.addEventListener('mousemove', (ev) => {
    if (!drag) return;
    const dx = ev.clientX - drag.startX;
    const dy = ev.clientY - drag.startY;

    if (Math.abs(dx) + Math.abs(dy) > 2) didDrag = true;

    switch (drag.kind) {
      case 'pan':
        state.view.offsetX = drag.origOffX + dx;
        state.view.offsetY = drag.origOffY + dy;
        redraw(state);
        break;
      case 'single': {
        const scale = state.view.scale || 1;
        drag.node.x = drag.origX + dx / scale;
        drag.node.y = drag.origY + dy / scale;
        redraw(state);
        break;
      }
      case 'multi': {
        const scale = state.view.scale || 1;
        for (const [n, orig] of drag.origPositions) {
          n.x = orig.x + dx / scale;
          n.y = orig.y + dy / scale;
        }
        redraw(state);
        break;
      }
      case 'resize': {
        const scale = state.view.scale || 1;
        drag.node.width = Math.max(60, drag.origW + dx / scale);
        drag.node.height = Math.max(30, drag.origH + dy / scale);
        redraw(state);
        break;
      }
    }
  }, { signal });

  window.addEventListener('mouseup', () => {
    if (drag) {
      canvas.style.cursor = drag.kind === 'resize' ? '' : 'grab';
      // A mutation happened only if the pointer actually moved (didDrag) AND
      // this gesture had a pre-snapshot (resize/single/multi — pan carries
      // none). Commit the pre-snapshot to the undo stack and persist. A bare
      // click or a pan reaches here with didDrag false or no pre → no undo
      // entry, no save.
      if (didDrag && drag.pre) {
        if (typeof _canvasPushSnapshot === 'function') _canvasPushSnapshot(state, drag.pre);
        if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      }
      drag = null;
    }
  }, { signal });

  canvas.addEventListener('click', (ev) => {
    if (didDrag) { didDrag = false; return; }
    const node = _nodeAt(ev.clientX, ev.clientY);
    if (node && typeof openFileInEditor === 'function' && node.file) {
      openFileInEditor(node.file, node.file);
    }
  }, { signal });

  // ── Double-click: create a new text node ─────────────────────
  canvas.addEventListener('dblclick', (ev) => {
    const node = _nodeAt(ev.clientX, ev.clientY);
    if (node) return; // double-click on existing node is a no-op
    const world = _Camera.worldFromScreen(state.view, canvas, ev.clientX, ev.clientY);
    const id = 'n' + Date.now().toString(36);
    const newNode = {
      id,
      type: 'text',
      x: world.x - 125, y: world.y - 30,
      width: 250, height: 60,
      text: '',
      color: null,
    };
    if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
    state.model.nodes.push(newNode);
    redraw(state);
  }, { signal });

  // ── Undo / redo (canvas-scoped) ───────────────────────────────
  // Cmd/Ctrl+Z and Cmd/Ctrl+Shift+Z, but ONLY when this leaf is the focused
  // pane (a canvas view mounts no CM6 editor, so this doesn't fight the
  // editor's own undo). Use the global _activeLeaf() accessor — the `state`
  // param here is the canvas CANVAS_STATE entry, not the app state, and the
  // app-state `const state` isn't on window. AbortController drops this on
  // leaf teardown.
  window.addEventListener('keydown', (ev) => {
    if (typeof _activeLeaf !== 'function' || _activeLeaf()?.id !== leafId) return;
    const mod = ev.metaKey || ev.ctrlKey;
    if (!mod || (ev.key || '').toLowerCase() !== 'z') return;
    ev.preventDefault();
    if (ev.shiftKey) {
      if (typeof _canvasRedo === 'function') _canvasRedo(leafId);
    } else if (typeof _canvasUndo === 'function') {
      _canvasUndo(leafId);
    }
  }, { signal });

  // ── Wheel zoom via shared helper ──────────────────────────────

  canvas.addEventListener('wheel', (ev) => {
    ev.preventDefault();
    _Camera.applyWheelZoom(state.view, canvas, ev);
    redraw(state);
  }, { signal, passive: false });

  // ── Hover cursor ───────────────────────────────────────────────

  canvas.addEventListener('mousemove', (ev) => {
    if (drag) return;
    const node = _nodeAt(ev.clientX, ev.clientY);
    if (node) {
      const world = _Camera.worldFromScreen(state.view, canvas, ev.clientX, ev.clientY);
      canvas.style.cursor = _resizeHandleAt(node, world.x, world.y) ? 'nwse-resize' : 'pointer';
    } else {
      canvas.style.cursor = 'grab';
    }
  }, { signal });

  canvas.addEventListener('mouseleave', () => {
    if (!drag) canvas.style.cursor = '';
  }, { signal });
}
