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
  applyWheelZoom(viewState, canvas, ev, bounds) {
    const rect = canvas.getBoundingClientRect();
    const cx = ev.clientX - rect.left;
    const cy = ev.clientY - rect.top;
    const factor = ev.deltaY < 0 ? this.ZOOM_FACTOR : 1 / this.ZOOM_FACTOR;
    const minScale = (bounds && bounds.minScale != null) ? bounds.minScale : this.MIN_SCALE;
    const maxScale = (bounds && bounds.maxScale != null) ? bounds.maxScale : this.MAX_SCALE;
    const oldScale = viewState.scale;
    const newScale = Math.max(minScale, Math.min(maxScale, oldScale * factor));
    viewState.offsetX = cx - (cx - viewState.offsetX) * (newScale / oldScale);
    viewState.offsetY = cy - (cy - viewState.offsetY) * (newScale / oldScale);
    viewState.scale = newScale;
    return newScale;
  },

  // Zoom to fit all nodes in the viewport with some padding. Used on
  // initial render and when the user presses "fit all".
  zoomToFit(viewState, canvas, bounds, padding, scaleBounds) {
    if (!canvas || !bounds || bounds.width <= 0 || bounds.height <= 0) return;
    const pad = padding || 40;
    const cw = canvas.clientWidth || canvas.width || 0;
    const ch = canvas.clientHeight || canvas.height || 0;
    if (cw <= 0 || ch <= 0) return;
    const availW = Math.max(1, cw - pad * 2);
    const availH = Math.max(1, ch - pad * 2);
    const scaleX = availW / bounds.width;
    const scaleY = availH / bounds.height;
    const minScale = (scaleBounds && scaleBounds.minScale != null) ? scaleBounds.minScale : this.MIN_SCALE;
    const maxScale = (scaleBounds && scaleBounds.maxScale != null) ? scaleBounds.maxScale : this.MAX_SCALE;
    const newScale = Math.min(scaleX, scaleY, maxScale);
    viewState.scale = Math.max(minScale, newScale);
    // Center the bounding box.
    viewState.offsetX = pad - bounds.minX * viewState.scale + (availW - bounds.width * viewState.scale) / 2;
    viewState.offsetY = pad - bounds.minY * viewState.scale + (availH - bounds.height * viewState.scale) / 2;
  },

  animateTo(state, bounds, padding, scaleBounds) {
    if (!state || !state.wrapperEl || !bounds) return;
    if (state._animRaf) {
      if (typeof cancelAnimationFrame === 'function') cancelAnimationFrame(state._animRaf);
      state._animRaf = 0;
    }
    const target = { offsetX: state.view.offsetX, offsetY: state.view.offsetY, scale: state.view.scale };
    this.zoomToFit(target, state.wrapperEl, bounds, padding, scaleBounds);
    if (typeof requestAnimationFrame !== 'function' || (typeof window !== 'undefined' && window.matchMedia && window.matchMedia('(prefers-reduced-motion: reduce)').matches)) {
      state.view.offsetX = target.offsetX;
      state.view.offsetY = target.offsetY;
      state.view.scale = target.scale;
      if (typeof drawCanvasScene === 'function') drawCanvasScene(state);
      return;
    }
    const start = { offsetX: state.view.offsetX, offsetY: state.view.offsetY, scale: state.view.scale };
    const t0 = performance.now();
    const dur = 200;
    const step = (now) => {
      const p = Math.min(1, (now - t0) / dur);
      const ease = 1 - Math.pow(1 - p, 3);
      state.view.offsetX = start.offsetX + (target.offsetX - start.offsetX) * ease;
      state.view.offsetY = start.offsetY + (target.offsetY - start.offsetY) * ease;
      state.view.scale = start.scale + (target.scale - start.scale) * ease;
      if (typeof _syncCanvasViewport === 'function') _syncCanvasViewport(state);
      if (typeof _syncCanvasSelectionMenu === 'function') _syncCanvasSelectionMenu(state.leafId, state);
      if (p < 1) {
        state._animRaf = requestAnimationFrame(step);
      } else {
        state._animRaf = 0;
        if (typeof drawCanvasScene === 'function') drawCanvasScene(state);
      }
    };
    state._animRaf = requestAnimationFrame(step);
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
    let panning = false, activePointerId = null, lastX = 0, lastY = 0;

    const startPan = (ev, pointerId) => {
      if (panning) return;
      const allowPan = _opts.allowPan ? _opts.allowPan(ev) : (ev.button === 1);
      if (ev.button === 1 || (ev.button === 0 && allowPan)) {
        panning = true;
        activePointerId = pointerId;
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
      viewState.offsetX += ev.clientX - lastX;
      viewState.offsetY += ev.clientY - lastY;
      lastX = ev.clientX;
      lastY = ev.clientY;
      if (typeof redraw === 'function') redraw();
    };
    const endPan = (pointerId) => {
      if (!panning) return;
      if (pointerId != null && activePointerId != null && pointerId !== activePointerId) return;
      const pid = activePointerId;
      panning = false;
      activePointerId = null;
      if (pid != null) {
        try { canvas.releasePointerCapture(pid); } catch (_) {}
      }
      canvas.style.cursor = 'grab';
    };

    canvas.addEventListener('pointerdown', (ev) => startPan(ev, ev.pointerId), { signal });
    window.addEventListener('pointermove', (ev) => movePan(ev, ev.pointerId), { signal });
    window.addEventListener('pointerup', (ev) => endPan(ev.pointerId), { signal });
    window.addEventListener('pointercancel', (ev) => endPan(ev.pointerId), { signal });
    canvas.addEventListener('lostpointercapture', (ev) => endPan(ev.pointerId), { signal });
    window.addEventListener('blur', () => endPan(null), { signal });

    // Synthetic MouseEvent fallback (headless tests without PointerEvent)
    canvas.addEventListener('mousedown', (ev) => startPan(ev, null), { signal });
    window.addEventListener('mousemove', (ev) => { if (panning && activePointerId === null) movePan(ev, null); }, { signal });
    window.addEventListener('mouseup', () => { if (panning && activePointerId === null) endPan(null); }, { signal });

    canvas.addEventListener('wheel', (ev) => {
      ev.preventDefault();
      _Camera.applyWheelZoom(viewState, canvas, ev);
      if (typeof redraw === 'function') redraw();
    }, { signal, passive: false });
  },
};
