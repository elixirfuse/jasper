/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas.js
   .canvas (JSONCanvas) parsing + mount/draw orchestration — EH-0007 first
   vertical slice.

   Parses raw .canvas file text into an in-memory { nodes, edges } model with
   schema guards, matching the JSONCanvas 1.0 field shapes mapped in EH-0025
   (reference/feature-map/cards/EH-0025-deep-dive-canvas-canvas-json-node-edge-editor.md).

   Individual malformed nodes/edges are dropped rather than aborting the
   whole parse (mirrors Obsidian's tolerant importData@6208637 per EH-0025's
   notes: "unknown types dropped"). A structurally invalid *document*
   (unparsable JSON, or a root that isn't an object) throws CanvasParseError
   instead — that's not recoverable per-item, so the caller must decide how
   to surface it (toast, fall back to an empty canvas, ...).

   Also owns per-leaf mount/draw orchestration: mountCanvasScene()/
   drawCanvasScene() draw the parsed model's text/file/link cards and bezier
   edges onto a <canvas>, with wheel-zoom-around-cursor and background-drag
   pan (canvas/interactions.js) reusing the camera-transform math from
   graph/interactions.js (world = (screen - offset) / scale); the draw
   primitives themselves live in canvas/render.js (both loaded before this
   file — see index.html's script-order comment block). Per-leaf state lives
   in `CANVAS_STATE` (leafId -> state), the same Map-keyed-by-leafId pattern
   as graph.js's `graphState` — split panes can each show a live canvas tab
   without one leaf's pan/zoom clobbering another's. Wiring '.canvas' into
   the view registry (src/js/views.js) is a later bite of this same card
   (EH-0007); nothing here touches the DOM outside the <canvas> element it's
   handed. Real embedded content for file/link nodes (rendered markdown,
   images) is a follow-on — this first slice draws a labeled placeholder card
   so the node's presence/position/edges are all visible and pannable/zoomable.
   ═══════════════════════════════════════════════════════ */

'use strict';

// JSONCanvas 1.0 node types Jasper knows how to render (text/file/media
// embed, group). Anything else is a forward-compat unknown type and its
// node is dropped, matching Obsidian's importData behavior.
const CANVAS_NODE_TYPES = new Set(['text', 'file', 'link', 'group']);

// Edge endpoint side/end enums (JSONCanvas spec). An edge with an
// out-of-enum value for these falls back to 'undefined' (auto-computed side)
// or 'none' (no arrowhead) rather than being dropped — these are cosmetic,
// not structural, so a bad value shouldn't cost the whole edge.
const CANVAS_EDGE_SIDES = new Set(['top', 'right', 'bottom', 'left']);
const CANVAS_EDGE_ENDS = new Set(['none', 'arrow']);

// Fallback geometry for a node whose x/y/width/height are missing or not
// finite numbers. Matches Obsidian's default new-text-card footprint
// closely enough for a first-render sanity size; the user's saved geometry
// (when present and valid) always wins.
const CANVAS_DEFAULT_WIDTH = 250;
const CANVAS_DEFAULT_HEIGHT = 60;

class CanvasParseError extends Error {
  constructor(message) {
    super(message);
    this.name = 'CanvasParseError';
  }
}

// Parses raw .canvas file text (JSON) into { nodes, edges }.
// Throws CanvasParseError for:
//   - invalid JSON (JSON.parse failure)
//   - a root value that isn't a plain object (array/string/number/null)
// Never throws for malformed individual nodes/edges — those are silently
// skipped so one bad entry can't blank the whole canvas.
function parseCanvasFile(text) {
  let raw;
  try {
    raw = JSON.parse(text);
  } catch (err) {
    throw new CanvasParseError(`Invalid JSON: ${err.message}`);
  }
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    throw new CanvasParseError('Canvas root must be a JSON object');
  }

  const rawNodes = Array.isArray(raw.nodes) ? raw.nodes : [];
  const rawEdges = Array.isArray(raw.edges) ? raw.edges : [];

  const nodes = [];
  const nodeIds = new Set();
  for (const n of rawNodes) {
    const node = _normalizeCanvasNode(n);
    // Skip nodes with a duplicate id too — an edge referencing a duplicated
    // id would be ambiguous, and the first occurrence wins (JSON object
    // insertion order), matching how a Map/dict-based importData would.
    if (node && !nodeIds.has(node.id)) {
      nodes.push(node);
      nodeIds.add(node.id);
    }
  }

  const edges = [];
  const edgeIds = new Set();
  for (const e of rawEdges) {
    const edge = _normalizeCanvasEdge(e, nodeIds);
    if (edge && !edgeIds.has(edge.id)) {
      edges.push(edge);
      edgeIds.add(edge.id);
    }
  }

  return { nodes, edges };
}

// Validates + normalizes one raw node entry. Returns null (drop) when the
// entry is structurally unusable: not an object, missing/non-string id, or
// an unrecognized/missing 'type'. Geometry (x/y/width/height) is guarded
// but never a drop reason — bad geometry falls back to defaults so a
// visually-misplaced node still renders and can be fixed, rather than
// silently vanishing.
function _normalizeCanvasNode(n) {
  if (!n || typeof n !== 'object') return null;
  if (typeof n.id !== 'string' || n.id.length === 0) return null;
  if (typeof n.type !== 'string' || !CANVAS_NODE_TYPES.has(n.type)) return null;

  const node = {
    id: n.id,
    type: n.type,
    x: _finiteOr(n.x, 0),
    y: _finiteOr(n.y, 0),
    width: _finitePositiveOr(n.width, CANVAS_DEFAULT_WIDTH),
    height: _finitePositiveOr(n.height, CANVAS_DEFAULT_HEIGHT),
    color: typeof n.color === 'string' ? n.color : null,
  };

  // Type-specific fields (JSONCanvas spec, confirmed against EH-0025's
  // observed P5/I5/F5/R5 node classes). A node missing its type's required
  // field still renders (as an empty card) rather than being dropped — an
  // author can fix the reference; losing geometry/position on open would be
  // worse than showing a blank card.
  switch (n.type) {
    case 'text':
      node.text = typeof n.text === 'string' ? n.text : '';
      break;
    case 'file':
      node.file = typeof n.file === 'string' ? n.file : '';
      node.subpath = typeof n.subpath === 'string' ? n.subpath : null;
      break;
    case 'link':
      node.url = typeof n.url === 'string' ? n.url : '';
      break;
    case 'group':
      node.label = typeof n.label === 'string' ? n.label : '';
      node.background = typeof n.background === 'string' ? n.background : null;
      node.backgroundStyle = typeof n.backgroundStyle === 'string' ? n.backgroundStyle : null;
      break;
  }

  return node;
}

// Validates + normalizes one raw edge entry. Returns null (drop) when the
// entry is structurally unusable: not an object, missing/non-string id, or
// fromNode/toNode that don't reference a node id already accepted into this
// parse (dangling edges would crash a renderer trying to look up endpoint
// positions). `nodeIds` is the set built from the nodes pass — callers must
// parse nodes first.
function _normalizeCanvasEdge(e, nodeIds) {
  if (!e || typeof e !== 'object') return null;
  if (typeof e.id !== 'string' || e.id.length === 0) return null;
  if (typeof e.fromNode !== 'string' || !nodeIds.has(e.fromNode)) return null;
  if (typeof e.toNode !== 'string' || !nodeIds.has(e.toNode)) return null;

  return {
    id: e.id,
    fromNode: e.fromNode,
    toNode: e.toNode,
    // 'undefined' (not null) signals "no explicit side" to a renderer, which
    // is expected to auto-compute the best side from relative node
    // positions (mirrors EH-0025's V5() auto-side helper) rather than
    // treating a missing side as an error.
    fromSide: CANVAS_EDGE_SIDES.has(e.fromSide) ? e.fromSide : undefined,
    toSide: CANVAS_EDGE_SIDES.has(e.toSide) ? e.toSide : undefined,
    fromEnd: CANVAS_EDGE_ENDS.has(e.fromEnd) ? e.fromEnd : 'none',
    toEnd: CANVAS_EDGE_ENDS.has(e.toEnd) ? e.toEnd : 'arrow',
    color: typeof e.color === 'string' ? e.color : null,
    label: typeof e.label === 'string' ? e.label : null,
  };
}

// Returns `v` if it's a finite number, else `fallback`. Guards against
// NaN/Infinity/strings/missing fields poisoning downstream canvas math.
function _finiteOr(v, fallback) {
  return typeof v === 'number' && Number.isFinite(v) ? v : fallback;
}

// Same as _finiteOr but additionally rejects <= 0 — a zero/negative
// width/height would make a node invisible or invert its bounding box.
function _finitePositiveOr(v, fallback) {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : fallback;
}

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

// ── Undo / Redo ────────────────────────────────────────────
// Each canvas leaf maintains independent undo/redo stacks. Mutations
// (node drag, resize, delete, create) push the pre-mutation snapshot
// before applying the change. Undo pops the oldest snapshot; redo
// pops from the redo stack.

const MAX_UNDO_DEPTH = 50;

// Snapshot the current nodes + edges arrays (shallow clone of objects)
// so undo can restore exact positions. Called by interactions.js before
// any mutation starts (on mousedown).
function _canvasSnapshot(state) {
  state._undoStack ||= [];
  state._redoStack ||= [];
  // Deep-ish clone: clone each node/edge object so mutations don't
  // retroactively corrupt the undo snapshot.
  const nodes = (state.model.nodes || []).map(n => ({ ...n }));
  const edges = (state.model.edges || []).map(e => ({ ...e }));
  state._undoStack.push({ nodes, edges });
  // Cap the stack.
  while (state._undoStack.length > MAX_UNDO_DEPTH) state._undoStack.shift();
  // Clear redo — a new mutation invalidates the redo chain.
  state._redoStack.length = 0;
}

// Pop the latest snapshot from the undo stack (or the redo stack) and
// restore it. Pushes the current state to the opposite stack so the
// operation is reversible.
function _canvasUndo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state) return;
  _canvasSwapStack(state, '_undoStack', '_redoStack');
}

function _canvasRedo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state) return;
  _canvasSwapStack(state, '_redoStack', '_undoStack');
}

function _canvasSwapStack(state, fromKey, toKey) {
  const from = state[fromKey];
  if (!from || from.length === 0) return;
  const snapshot = from.pop();
  // Push current state to the opposite stack.
  const to = state[toKey];
  to.push({
    nodes: (state.model.nodes || []).map(n => ({ ...n })),
    edges: (state.model.edges || []).map(e => ({ ...e })),
  });
  while (to.length > MAX_UNDO_DEPTH) to.shift();
  // Restore snapshot.
  state.model.nodes = snapshot.nodes.map(n => ({ ...n }));
  state.model.edges = snapshot.edges.map(e => ({ ...e }));
  drawCanvasScene(state);
}
