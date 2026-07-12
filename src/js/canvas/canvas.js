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

// ── Empty-state node creation ──────────────────────────────
// Handlers for the canvas-add-blank/from-note/media buttons (actions.js
// routes their data-action clicks here). Unlike interactions.js's
// dblclick-create, a button click has no cursor position to place the new
// node at, so all three drop the node at the current viewport's center.
function _canvasDefaultPlacement(state) {
  const scale = state.view.scale || 1;
  const w = (state.canvas && state.canvas.width) || 800;
  const h = (state.canvas && state.canvas.height) || 600;
  return { x: (w / 2 - state.view.offsetX) / scale, y: (h / 2 - state.view.offsetY) / scale };
}

// The empty-state buttons only exist while .canvas-empty is showing (no
// nodes yet), which means mountCanvasScene never ran for this leaf
// (_loadCanvasTab skips it for an empty model — see view_mounts.js). Wire up
// the scene canvas now, the same way opening a pre-populated .canvas file
// would, then flip the empty/scene visibility.
function _canvasRevealScene(leafId, state) {
  const canvasEl = _leafEl(leafId, 'canvas-scene');
  const emptyEl = _leafEl(leafId, 'canvas-empty');
  const container = _leafEl(leafId, 'view-canvas');
  emptyEl?.classList.add('hidden');
  canvasEl?.classList.remove('hidden');
  if (!state.canvas && canvasEl) mountCanvasScene(leafId, canvasEl, container, state.model);
}

// Shared infrastructure for canvas node creation: ensure state, compute default
// placement, snapshot for undo, push the node, reveal the scene, redraw, and
// schedule a debounced save. `createNode(state, pos)` returns the node literal
// to push — extracted so every canvas-add path shares this 7-step sequence
// rather than each duplicating the boilerplate (EH-0002).
function _canvasAddNode(leafId, createNode) {
  const state = _ensureCanvasState(leafId);
  const pos = _canvasDefaultPlacement(state);
  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
  state.model.nodes.push(createNode(state, pos));
  _canvasRevealScene(leafId, state);
  drawCanvasScene(state);
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
}

function canvasAddBlankCard(leafId) {
  _canvasAddNode(leafId, (_s, pos) => ({
    id: 'n' + Date.now().toString(36),
    type: 'text',
    x: pos.x - 125, y: pos.y - 30, width: 250, height: 60,
    text: '', color: null,
  }));
}

// Shared by canvasAddFromNote/canvasAddMedia: both append a JSONCanvas
// 'file' node (the spec makes no node-type distinction between an embedded
// note and an embedded media file — only the referenced path's extension
// differs), so the mutation logic is identical; only the quick-switcher
// filter predicate differs.
function _canvasAddFileNode(leafId, file) {
  if (!file || !file.rel_path) return;
  _canvasAddNode(leafId, (_s, pos) => ({
    id: 'n' + Date.now().toString(36),
    type: 'file',
    x: pos.x - 100, y: pos.y - 60, width: 200, height: 120,
    file: file.rel_path, subpath: null, color: null,
  }));
}

function canvasAddFromNote(leafId) {
  if (typeof openQuickSwitcher !== 'function') return;
  openQuickSwitcher({
    filter: (f) => f.name.toLowerCase().endsWith('.md'),
    onPick: (f) => _canvasAddFileNode(leafId, f),
  });
}

// Extensions Jasper's own postprocessors/embeds already know how to render
// inline (images, video, audio, PDF) — a reasonable "media" scope without
// inventing a new file-type registry for this first slice.
const CANVAS_MEDIA_EXTENSIONS = [
  '.png', '.jpg', '.jpeg', '.gif', '.svg', '.webp', '.bmp',
  '.mp4', '.mov', '.webm', '.mp3', '.wav', '.ogg', '.m4a', '.pdf',
];
function canvasAddMedia(leafId) {
  if (typeof openQuickSwitcher !== 'function') return;
  openQuickSwitcher({
    filter: (f) => CANVAS_MEDIA_EXTENSIONS.some(ext => f.name.toLowerCase().endsWith(ext)),
    onPick: (f) => _canvasAddFileNode(leafId, f),
  });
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
