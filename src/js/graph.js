/* ═══════════════════════════════════════════════════════
   JASPER UI — graph.js
   Animated canvas graph view.

   Edges come from the metadata cache (the single source of truth for link
   resolution) via api.getGraphEdges(), NOT a re-derived link map. Each edge is
   { source, target, weight } where source/target are vault-relative paths.
   ═══════════════════════════════════════════════════════ */

'use strict';

let graphAnimFrame = null;

// Cache of the most recently fetched real edges, so re-entry (e.g. resizing
// back into the graph tab) doesn't flash an empty edge set before the next
// fetch resolves. Shape: GraphEdge[] = [{ source, target, weight }].
let graphEdges = [];

/// Fetch real link edges from the metadata cache and (re)draw the graph.
/// Called when the graph tab becomes active. Edges are stored on `graphEdges`
/// before drawing so a synchronous re-draw can reuse them.
async function drawGraph() {
  if (graphAnimFrame) { cancelAnimationFrame(graphAnimFrame); graphAnimFrame = null; }
  const canvas = $('graph-canvas');
  if (!canvas) return;
  const container = $('view-graph');
  if (!container || container.classList.contains('hidden')) return;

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
  _renderGraph(canvas, container);
}

/// Synchronous canvas render using the current `graphEdges`. The animation loop
/// lives here; it is cancelled by `cancelAnimationFrame(graphAnimFrame)` when
/// leaving the graph tab (see views.js).
function _renderGraph(canvas, container) {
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
      // 6–14 px depending on degree; unlinked notes stay small.
      r: 6 + Math.min(8, d * 2),
    };
  });

  // path -> node lookup so we can resolve edge endpoints to rendered nodes.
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

    // Update positions (gentle drift).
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
      const linked = (degree[n.path] || 0) > 0;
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

    graphAnimFrame = requestAnimationFrame(frame);
  }
  graphAnimFrame = requestAnimationFrame(frame);
}
