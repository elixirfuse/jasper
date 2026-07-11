/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas.js
   .canvas (JSONCanvas) mount/draw orchestration — EH-0007 first
   vertical slice.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Rendering: per-leaf state ─────────────────────────────
// leafId -> { model: {nodes,edges}, view: {offsetX,offsetY,scale}, canvas,
// container, interactionCtl }. Keyed by leafId (not a bare module global) so
// two split panes can each show their own canvas file with independent
// pan/zoom, mirroring graph.js's `graphState` Map.
const CANVAS_STATE = new Map();

function _ensureCanvasState(leafId) {
  let s = CANVAS_STATE.get(leafId);
  if (!s) {
    s = {
      model: { nodes: [], edges: [] },
      view: { offsetX: 0, offsetY: 0, scale: 1 }, // camera: world = (screen - offset) / scale
      canvas: null,
      container: null,
      interactionCtl: null,
      // ResizeObserver on this leaf's container. Without it, canvas.width/height
      // are captured once at mount and go stale after a split-drag or window
      // resize, so rendering turns blurry/pixelated. Per-leaf so two canvas tabs
      // each track their own pane; disconnected in disposeCanvasLeaf (mirrors
      // graph.js's state.resizeObs).
      resizeObs: null,
    };
    CANVAS_STATE.set(leafId, s);
  }
  return s;
}

// Read-only accessor, exposed so a headless fixture can inspect view/model
// state without canvas.js leaking bare globals that would collide across leaves.
function _canvasStateFor(leafId) {
  return CANVAS_STATE.get(leafId) || null;
}

// Mount (or re-mount) `leafId`'s canvas view: stores the parsed `model`
// ({nodes,edges} from parseCanvasFile), sizes `canvasEl` to `containerEl`,
// (re)attaches pan/zoom interactions, and draws the first frame. Safe to call
// again on the same leaf (e.g. re-opening a .canvas tab) — it replaces the
// model and resets interactions rather than accumulating listeners.
function mountCanvasScene(leafId, canvasEl, containerEl, model) {
  const state = _ensureCanvasState(leafId);
  state.canvas = canvasEl || null;
  state.container = containerEl || null;
  state.model = model && typeof model === 'object'
    ? { nodes: Array.isArray(model.nodes) ? model.nodes : [], edges: Array.isArray(model.edges) ? model.edges : [] }
    : { nodes: [], edges: [] };
  if (!state.canvas) return;
  _resizeCanvasToContainer(state);
  // _attachCanvasInteractions lives in canvas/interactions.js (loaded before
  // this file); drawCanvasScene is passed in explicitly as its redraw
  // callback rather than relying on interactions.js calling a global by name.
  _attachCanvasInteractions(leafId, state, drawCanvasScene);
  drawCanvasScene(state);
  // Keep the canvas backing store in sync with its container across split-drag
  // and window resize. A prior observer from an earlier mount on this same leaf
  // must be dropped first, or resizes fan out to stale callbacks. The initial
  // fire has the size we just set, so the equality guard makes it a no-op.
  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  if (state.container && typeof ResizeObserver !== 'undefined') {
    state.resizeObs = new ResizeObserver(() => {
      const c = state.container, cv = state.canvas;
      if (!c || !cv) return;
      const w = c.clientWidth, h = c.clientHeight;
      if (!w || !h || (w === cv.width && h === cv.height)) return; // no real change
      _resizeCanvasToContainer(state);
      drawCanvasScene(state);
    });
    state.resizeObs.observe(state.container);
  }
}

// Tear down `leafId`'s canvas interaction listeners and drop its state. Call
// on leaf close, mirroring graph.js's disposeGraphLeaf.
function disposeCanvasLeaf(leafId) {
  const state = CANVAS_STATE.get(leafId);
  if (!state) return;
  if (state.interactionCtl) { state.interactionCtl.abort(); state.interactionCtl = null; }
  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  CANVAS_STATE.delete(leafId);
}

function _resizeCanvasToContainer(state) {
  const canvas = state.canvas, container = state.container;
  if (!canvas || !container) return;
  canvas.width = container.clientWidth || canvas.width || 1;
  canvas.height = container.clientHeight || canvas.height || 1;
}

// ── Rendering: draw one frame ──────────────────────────────
// Node/edge draw primitives (_drawGroupNode, _drawCanvasNode, _drawCanvasEdge,
// color/text helpers) live in canvas/render.js (loaded before this file);
// this function is just the per-frame orchestrator, drawing `state.model`
// into `state.canvas` under the current camera transform (groups → edges →
// cards, in that z-order). Pure/synchronous — callers (interactions,
// mountCanvasScene) redraw on demand rather than running a continuous rAF
// loop, since nothing here animates on its own (unlike graph.js's force
// simulation).
function drawCanvasScene(state) {
  const canvas = state.canvas;
  if (!canvas) return;
  const ctx = canvas.getContext('2d');
  if (!ctx) return;
  const W = canvas.width, H = canvas.height;
  ctx.clearRect(0, 0, W, H);
  ctx.save();
  ctx.translate(state.view.offsetX, state.view.offsetY);
  ctx.scale(state.view.scale, state.view.scale);

  const byId = Object.create(null);
  for (const n of state.model.nodes) byId[n.id] = n;

  // Groups draw first (background layer) so cards visually sit on top of them.
  for (const n of state.model.nodes) {
    if (n.type === 'group') _drawGroupNode(ctx, n);
  }
  // Edges next, so cards' fills occlude edge endpoints instead of edges
  // drawing over card content.
  for (const e of state.model.edges) {
    const from = byId[e.fromNode], to = byId[e.toNode];
    if (from && to) _drawCanvasEdge(ctx, from, to, e);
  }
  for (const n of state.model.nodes) {
    if (n.type !== 'group') _drawCanvasNode(ctx, n);
  }

  ctx.restore();
}

// ── HD PNG Export ───────────────────────────────────────────
// Renders the current viewport at 2x resolution to an offscreen canvas,
// then triggers a download.
function exportCanvasPng(leafId, filename) {
  const state = _canvasStateFor(leafId);
  if (!state || !state.canvas) return;
  const src = state.canvas;
  const scale = 2;
  const w = src.width * scale;
  const h = src.height * scale;
  const offscreen = document.createElement('canvas');
  offscreen.width = w;
  offscreen.height = h;
  const ctx = offscreen.getContext('2d');
  if (!ctx) return;
  ctx.scale(scale, scale);
  ctx.drawImage(src, 0, 0);
  const a = document.createElement('a');
  a.download = filename || 'canvas.png';
  a.href = offscreen.toDataURL('image/png');
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
}
