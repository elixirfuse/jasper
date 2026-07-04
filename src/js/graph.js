/* ═══════════════════════════════════════════════════════
   JASPER UI — graph.js
   Animated canvas graph view (EH-0018).

   Edges come from the metadata cache (the single source of truth for link
   resolution) via api.getGraphEdges(), NOT a re-derived link map. Each edge is
   { source, target, weight } where source/target are vault-relative paths.

   Interaction model (pure JS, no deps):
   - Click a node → openFileInEditor(name, path) in the active leaf.
   - Wheel → zoom around the cursor (scale clamped to [0.2, 4]).
   - Drag the background → pan (offset). Drag also suppresses the click that
     ends it so a panning gesture never opens a note.
   - Hover a node → cursor:pointer + a positioned DOM tooltip with the name.
   - Drift physics still run in world coords; the viewport is a pure camera
     transform layered on top via ctx.translate/scale.

   Per-leaf state (EH-0018 multi-leaf fix): splitLeaf() lets two leaves each
   show an active Graph tab at once, so every piece of render/interaction
   state (nodes, camera, canvas/container refs, rAF handle, listener
   controller) lives in one entry per leafId in `graphState` below — never a
   bare module-scope global — so opening/redrawing one leaf's graph can never
   freeze or unbind another leaf's.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Cache of the most recently fetched real edges, so re-entry (e.g. resizing
// back into the graph tab) doesn't flash an empty edge set before the next
// fetch resolves. Shape: GraphEdge[] = [{ source, target, weight }]. Shared
// across leaves deliberately — it's the vault-wide link cache, not per-view.
let graphEdges = [];

// leafId -> { nodes, view, canvas, container, tooltip, animFrame, interactionCtl }
const graphState = new Map();

function _newGraphLeafState() {
  return {
    nodes: [],                              // [{ x, y, vx, vy, name, path, r, degree }]
    view: { offsetX: 0, offsetY: 0, scale: 1 }, // camera: world = (screen - offset) / scale
    canvas: null,
    container: null,
    tooltip: null,
    animFrame: null,
    interactionCtl: null,
  };
}

function _ensureGraphState(leafId) {
  let s = graphState.get(leafId);
  if (!s) { s = _newGraphLeafState(); graphState.set(leafId, s); }
  return s;
}

// Read-only accessor for a leaf's graph state (null if that leaf has never
// drawn a graph). Exposed so the headless test can inspect nodes/view without
// graph.js leaking bare globals that would collide across leaves.
function _graphStateFor(leafId) {
  return graphState.get(leafId) || null;
}

/// Fetch real link edges from the metadata cache and (re)draw the graph for
/// `leafId`. Called when that leaf's graph tab becomes active. Edges are
/// stored on `graphEdges` before drawing so a synchronous re-draw can reuse
/// them.
///
/// The canvas/container are resolved through `_leafEl` (views.js) — the
/// workspace template uses data-role, not globally-unique ids, since every
/// cloned leaf stamps the same id onto its canvas. `_leafEl` returning null
/// (leaf closed/not yet mounted) makes this a no-op rather than falling back
/// to a global id lookup that could silently redraw a DIFFERENT leaf's canvas.
async function drawGraph(leafId) {
  const state = _ensureGraphState(leafId);

  const canvas = _leafEl(leafId, 'graph-canvas');
  if (!canvas) return;
  const container = _leafEl(leafId, 'view-graph');
  if (!container || container.classList.contains('hidden')) return;

  // Reselecting an already-live graph tab (same canvas, loop still running):
  // skip the edge re-fetch and node re-randomization below, nothing changed.
  if (state.canvas === canvas && state.animFrame) return;

  if (state.animFrame) { cancelAnimationFrame(state.animFrame); state.animFrame = null; }
  state.canvas = canvas;
  state.container = container;

  // Outside the Tauri runtime (headless tests) there is no edge source — draw
  // an empty graph so the canvas still initialises without throwing.
  if (window.__TAURI__ && typeof api !== 'undefined' && api.getGraphEdges) {
    try {
      graphEdges = await api.getGraphEdges();
      if (!Array.isArray(graphEdges)) graphEdges = [];
    } catch (_e) {
      graphEdges = []; // transient; draw with whatever we last had (now none)
    }
  }
  _renderGraph(state, canvas, container);
  _attachGraphInteractions(leafId, state);
}

/// Synchronous canvas render using the current `graphEdges`. The animation
/// loop lives here; it is cancelled by `_teardownGraph(leafId)` / a fresh
/// `drawGraph(leafId)` call when leaving/re-entering that leaf's graph tab.
function _renderGraph(state, canvas, container) {
  canvas.width  = container.clientWidth;
  canvas.height = container.clientHeight;
  const ctx = canvas.getContext('2d');
  const W = canvas.width, H = canvas.height;

  // Build nodes from vault files — but only those that are real markdown files.
  // `.canvas` files are kept too (they can be linked), everything else is noise.
  const files = VAULT.filter(f => f.type === 'file');

  // Node radius scales gently with the number of incoming edges (degree), so
  // hub notes read as bigger. Precompute target degree from the edge list.
  const degree = {};
  for (const e of graphEdges) {
    degree[e.target] = (degree[e.target] || 0) + e.weight;
    degree[e.source] = (degree[e.source] || 0) + e.weight;
  }

  const nodes = files.map((f, i) => {
    const angle = (i / Math.max(files.length, 1)) * Math.PI * 2;
    const r = Math.min(W, H) * 0.34;
    const d = degree[f.rel_path] || 0;
    return {
      x: W / 2 + Math.cos(angle) * r + (Math.random() - 0.5) * 40,
      y: H / 2 + Math.sin(angle) * r + (Math.random() - 0.5) * 40,
      vx: (Math.random() - 0.5) * 0.3,
      vy: (Math.random() - 0.5) * 0.3,
      name: f.name.replace('.md', '').replace('.canvas', ''),
      path: f.rel_path,
      degree: d, // read directly by the tooltip's orphan check — no parallel map
      // 6–14 px depending on degree; unlinked notes stay small.
      r: 6 + Math.min(8, d * 2),
    };
  });
  state.nodes = nodes;

  // path -> node lookup so we can resolve edge endpoints to rendered nodes.
  // Local to this render pass only; nothing outside `frame()` needs it.
  const byPath = {};
  for (const n of nodes) byPath[n.path] = n;

  // Pre-resolve edges to node pairs once (not every frame). An edge is kept
  // only if both endpoints are visible files; edges to unresolved/dangling
  // targets have no node and are dropped, matching what the cache resolved.
  const resolvedEdges = [];
  for (const e of graphEdges) {
    const a = byPath[e.source];
    const b = byPath[e.target];
    if (a && b && a !== b) resolvedEdges.push({ a, b, w: e.weight || 1 });
  }

  function frame() {
    ctx.clearRect(0, 0, W, H);

    // Apply the camera transform around the world draw. The drift physics
    // below still operate on world coords; this save/restore is what makes
    // pan/zoom a layered view rather than a coordinate rewrite.
    ctx.save();
    ctx.translate(state.view.offsetX, state.view.offsetY);
    ctx.scale(state.view.scale, state.view.scale);

    // Update positions (gentle drift) in world coords.
    nodes.forEach(n => {
      n.x += n.vx;
      n.y += n.vy;
      if (n.x < 20 || n.x > W - 20) n.vx *= -1;
      if (n.y < 20 || n.y > H - 20) n.vy *= -1;
    });

    // Draw real edges (from the metadata cache).
    for (const { a, b, w } of resolvedEdges) {
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      // Stronger edges read as slightly brighter / thicker.
      ctx.strokeStyle = w > 1 ? 'rgba(124,58,237,0.5)' : 'rgba(124,58,237,0.28)';
      ctx.lineWidth = w > 1 ? 1.5 : 1;
      ctx.stroke();
    }

    // Draw nodes.
    nodes.forEach(n => {
      ctx.beginPath();
      ctx.arc(n.x, n.y, n.r, 0, Math.PI * 2);
      const linked = n.degree > 0;
      ctx.fillStyle = linked ? '#7c3aed' : '#5b5b7a';
      ctx.fill();
      ctx.strokeStyle = linked ? '#9d6af5' : '#7c7c9a';
      ctx.lineWidth = 1.5;
      ctx.stroke();

      // Label.
      ctx.fillStyle = 'rgba(220,221,222,0.75)';
      ctx.font = '10px -apple-system, sans-serif';
      ctx.textAlign = 'center';
      ctx.fillText(n.name, n.x, n.y + n.r + 12);
    });

    ctx.restore();
    state.animFrame = requestAnimationFrame(frame);
  }
  state.animFrame = requestAnimationFrame(frame);
}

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
/// Exposed (no underscore-prefixed obscurity) so the headless fixture can drive
/// it directly with synthetic coordinates instead of dispatching real events.
function _graphNodeAt(leafId, clientX, clientY) {
  const state = _graphStateFor(leafId);
  if (!state || state.nodes.length === 0) return null;
  const { x, y } = _worldFromScreen(state, clientX, clientY);
  // Iterate in reverse so the last-drawn (topmost) node wins a tie.
  for (let i = state.nodes.length - 1; i >= 0; i--) {
    const n = state.nodes[i];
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
  tip.textContent = node.degree > 0 ? node.name : (node.name + ' (orphan)');
  const cRect = state.container.getBoundingClientRect();
  // Position relative to the container; clamp inside its bounds.
  let left = clientX - cRect.left + 12;
  let top  = clientY - cRect.top  + 12;
  // Rough tooltip size estimate to keep it on-screen.
  const estW = tip.offsetWidth || 120;
  const estH = tip.offsetHeight || 24;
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

/// Tear down `leafId`'s graph tab: cancel its rAF loop, abort its interaction
/// listeners (one AbortController.abort() removes every addEventListener call
/// in _attachGraphInteractions), and drop its tooltip. Called by views.js from
/// the two spots that switch that leaf away from its graph tab. No-op if the
/// leaf never drew a graph (e.g. it's been showing a markdown tab all along).
function _teardownGraph(leafId) {
  const state = graphState.get(leafId);
  if (!state) return;
  if (state.animFrame) { cancelAnimationFrame(state.animFrame); state.animFrame = null; }
  if (state.interactionCtl) { state.interactionCtl.abort(); state.interactionCtl = null; }
  if (state.tooltip && state.tooltip.isConnected) state.tooltip.remove();
  state.tooltip = null;
  state.canvas = null;
  state.container = null;
}

// _leafEl is defined in views.js (loaded AFTER this file) — safe here only
// because drawGraph's sole caller (views.js's renderEditorForActiveTab)
// invokes it via setTimeout, deferred until every script has finished
// loading. See src/index.html's script-order comment block.
