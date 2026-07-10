/* ═══════════════════════════════════════════════════════
   JASPER UI — camera.js
   Shared pan/zoom camera math extracted from graph/interactions.js and
   canvas/interactions.js (both duplicated ~40 lines of wheel-zoom-around-
   cursor + world↔screen transform logic). Loaded before both graph.js
   and canvas.js in index.html.

   viewState shape: { offsetX, offsetY, scale }
   The canvas/graph state objects store this under `.view`.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _Camera = {
  // Scale bounds shared by graph and canvas.
  MIN_SCALE: 0.2,
  MAX_SCALE: 4.0,
  ZOOM_FACTOR: 1.1,

  // Convert screen-space (clientX/Y relative to canvas top-left) to
  // world-space coordinates.
  worldFromScreen(viewState, canvas, clientX, clientY) {
    const rect = canvas ? canvas.getBoundingClientRect() : { left: 0, top: 0 };
    const x = clientX - rect.left - viewState.offsetX;
    const y = clientY - rect.top - viewState.offsetY;
    const s = viewState.scale || 1;
    return { x: x / s, y: y / s };
  },

  // Apply a wheel deltaY to the viewState, keeping the world point
  // under the cursor fixed. Returns the new scale.
  applyWheelZoom(viewState, canvas, ev) {
    const rect = canvas.getBoundingClientRect();
    const cx = ev.clientX - rect.left;
    const cy = ev.clientY - rect.top;
    const factor = ev.deltaY < 0 ? this.ZOOM_FACTOR : 1 / this.ZOOM_FACTOR;
    const oldScale = viewState.scale;
    const newScale = Math.max(this.MIN_SCALE, Math.min(this.MAX_SCALE, oldScale * factor));
    viewState.offsetX = cx - (cx - viewState.offsetX) * (newScale / oldScale);
    viewState.offsetY = cy - (cy - viewState.offsetY) * (newScale / oldScale);
    viewState.scale = newScale;
    return newScale;
  },

  // Zoom to fit all nodes in the viewport with some padding. Used on
  // initial render and when the user presses "fit all".
  zoomToFit(viewState, canvas, bounds, padding) {
    if (!canvas || !bounds || bounds.width <= 0 || bounds.height <= 0) return;
    const pad = padding || 40;
    const cw = canvas.width;
    const ch = canvas.height;
    const availW = cw - pad * 2;
    const availH = ch - pad * 2;
    const scaleX = availW / bounds.width;
    const scaleY = availH / bounds.height;
    const newScale = Math.min(scaleX, scaleY, this.MAX_SCALE);
    viewState.scale = Math.max(this.MIN_SCALE, newScale);
    // Center the bounding box.
    viewState.offsetX = pad - bounds.minX * viewState.scale + (availW - bounds.width * viewState.scale) / 2;
    viewState.offsetY = pad - bounds.minY * viewState.scale + (availH - bounds.height * viewState.scale) / 2;
  },

  // Compute the bounding box of all nodes in world coordinates.
  computeNodeBounds(nodes) {
    if (!nodes || nodes.length === 0) return null;
    let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
    for (const n of nodes) {
      const x = n.x || 0, y = n.y || 0;
      const w = n.width || 250, h = n.height || 60;
      minX = Math.min(minX, x);
      minY = Math.min(minY, y);
      maxX = Math.max(maxX, x + w);
      maxY = Math.max(maxY, y + h);
    }
    return { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY };
  },

  // Attach standard wheel zoom + background-drag pan listeners to a
  // canvas element. `viewState` is the .view object on the per-leaf state.
  // `redraw` is called after any transform change so the caller can
  // repaint. `signal` is an AbortSignal for cleanup.
  // `onBackgroundDrag` if provided, overrides the default pan behavior.
  attachViewportControls(canvas, viewState, redraw, signal, opts) {
    const _opts = opts || {};
    let panning = false, lastX = 0, lastY = 0;

    canvas.addEventListener('mousedown', (ev) => {
      // Middle button always pans. Left button pans only if not over a
      // node (caller can override via opts.allowPan).
      const allowPan = _opts.allowPan ? _opts.allowPan(ev) : (ev.button === 1);
      if (ev.button === 1 || (ev.button === 0 && allowPan)) {
        panning = true;
        lastX = ev.clientX;
        lastY = ev.clientY;
        canvas.style.cursor = 'grabbing';
        ev.preventDefault();
      }
    }, { signal });

    window.addEventListener('mousemove', (ev) => {
      if (!panning) return;
      viewState.offsetX += ev.clientX - lastX;
      viewState.offsetY += ev.clientY - lastY;
      lastX = ev.clientX;
      lastY = ev.clientY;
      if (typeof redraw === 'function') redraw();
    }, { signal });

    window.addEventListener('mouseup', () => {
      if (panning) { panning = false; canvas.style.cursor = 'grab'; }
    }, { signal });

    canvas.addEventListener('wheel', (ev) => {
      ev.preventDefault();
      _Camera.applyWheelZoom(viewState, canvas, ev);
      if (typeof redraw === 'function') redraw();
    }, { signal, passive: false });
  },
};
