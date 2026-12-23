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
   - Force-directed layout (graph/physics.js): repulsion between all node
     pairs, spring attraction along edges, gentle centering gravity, alpha
     cooling. Runs in world coords; the viewport is a pure camera transform
     layered on top via ctx.translate/scale.

   Per-leaf state (EH-0018 multi-leaf fix): splitLeaf() lets two leaves each
   show an active Graph tab at once, so every piece of render/interaction
   state (nodes, camera, canvas/container refs, rAF handle, listener
   controller) lives in one entry per leafId in `graphState` below — never a
   bare module-scope global — so opening/redrawing one leaf's graph can never
   freeze or unbind another leaf's.
   ═══════════════════════════════════════════════════════ */

'use strict';

// leafId -> { nodes, edges, view, canvas, container, tooltip, animFrame, ... }
const graphState = new Map();

// Camera fit: screen padding around the graph, and the largest zoom a fit may
// pick, so a 3-note vault frames at a readable size instead of giant circles.
const GRAPH_FIT_PADDING = 40;
const GRAPH_FIT_MAX_SCALE = 1.5;
// Physics run synchronously before the first draw. A small vault settles
// inside this budget, so the first frame is already the final, fitted layout;
// a large one gets a head start and animates the rest.
const GRAPH_WARMUP_MS = 40;

function _newGraphLeafState() {
  return {
    nodes: [],                              // [{ x, y, vx, vy, name, path, r, degree }]
    edges: [],                              // [{ source, target, weight }]
    renderToken: 0,                         // invalidated on redraw or teardown
    view: { offsetX: 0, offsetY: 0, scale: 1 }, // camera: world = (screen - offset) / scale
    // While true, every frame fits the camera to the active nodes, so the
    // view follows the layout as it settles, a filter change or a resize.
    // A wheel zoom or a pan (interactions.js) hands the camera to the user.
    autoFit: true,
    canvas: null,
    container: null,
    tooltip: null,
    animFrame: null,
    // Schedules one redraw if none is pending (set by _renderGraph, cleared by
    // _teardownGraph). The rAF loop stops once the sim settles; anything that
    // changes what is drawn (pan, zoom, hover, filter, theme, resize) calls
    // _kickGraph so an idle graph costs zero frames.
    kick: null,
    interactionCtl: null,
    // Force-sim cooling (graph/physics.js). alpha starts hot (1.0) on each
    // _renderGraph rebuild and decays toward ALPHA_MIN each tick; once below
    // ALPHA_MIN the rAF loop skips physics and just redraws. A full rebuild
    // (resize/re-enter) resets it to 1.0; a folder-filter toggle re-heats it
    // gently (to ~0.3 in filters.js) so it re-settles without snapping positions.
    alpha: 1.0,
    alphaDecay: 0.985,
    // ── Folder coloring + filter (§12 directory-based coloring) ──
    // Per-leaf so two graph tabs can each carry their own filter set. `folderColors`
    // maps folder → css color; recomputed from VAULT on each `_renderGraph` rebuild,
    // so the assignment is stable across re-renders within a session (same file
    // order → same color). `hiddenFolders` is the set the user toggled off via the
    // legend popover; it persists for the life of this leaf's graph tab. `activeNodes`
    // is the filtered subset actually drawn (and the only set `_graphNodeAt`
    // hit-tests), so a folder hidden by the filter can't be clicked open.
    folderColors: {},
    hiddenFolders: new Set(),
    // ── Tag coloring + filter (§12 tag coloring) ──
    // `fileTags` (path → tags[]) is the batched get_file_tags response, fetched
    // alongside edges in drawGraph. `tagColors` maps primary-tag → color (the
    // palette assignment mirrors folderColors). `hiddenTags` is the tag-mode
    // equivalent of hiddenFolders. `colorMode` ('folder'|'tag') selects which
    // dimension drives the fillStyle + the filter popover rows; it defaults to
    // 'folder' so existing users see no change on first open. Per-leaf so two
    // graph tabs can each sit in their own mode.
    fileTags: {},
    tagColors: {},
    hiddenTags: new Set(),
    colorMode: 'folder',
    activeNodes: [],
    // Edges resolved to node pairs over the ACTIVE set. Lives on state (not a
    // frame() closure local) so a folder-filter toggle can swap it in place and
    // the already-running rAF loop picks it up without a full node rebuild.
    resolvedEdges: [],
    // The popover DOM (one per leaf) so toggling reuses the same node. Rebuilt
    // from the live folderColors/hiddenFolders on each open — never goes stale.
    center: null,     // local graph: vault path of the centre note
    depth: 1,         // local graph: link hops shown around `center`
    filtersPanel: null,
    // Cleanup for the document-level click-outside dismiss listener armed by
    // toggleGraphFilters, so _teardownGraph / a close can remove it (raw
    // addEventListener, not on interactionCtl's AbortController).
    filtersDismiss: null,
    // ResizeObserver on this leaf's container. Without it, W/H captured
    // at render time go stale after a split-drag / window resize, so physics
    // centering and click hit-testing use the old dimensions. Per-leaf so two
    // graph tabs each track their own pane; disconnected in _teardownGraph.
    resizeObs: null,
  };
}

function _ensureGraphState(leafId) {
  let s = graphState.get(leafId);
  if (!s) { s = _newGraphLeafState(); graphState.set(leafId, s); }
  return s;
}

// The note a leaf's active graph tab is scoped to, or null for the full graph.
function _graphCenterFor(leafId) {
  const root = typeof state !== 'undefined' ? state.workspace?.root : null;
  const leaf = root && typeof findNodeById === 'function' ? findNodeById(root, leafId) : null;
  return leaf?.tabs?.find(t => t.id === leaf.activeTabId)?.center || null;
}

// Read-only accessor for a leaf's graph state (null if that leaf has never
// drawn a graph). Exposed so the headless test can inspect nodes/view without
// graph.js leaking bare globals that would collide across leaves.
function _graphStateFor(leafId) {
  return graphState.get(leafId) || null;
}

/// Fetch real link edges from the metadata cache and (re)draw the graph for
/// `leafId`. Called when that leaf's graph tab becomes active. Edges are
/// stored per-leaf on `state.edges` so concurrent leaves and teardowns stay
/// isolated.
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

  // The tab decides the scope: `center` is set for a local graph only. (The
  // app `state` global is shadowed by this function's per-leaf `state`.)
  const center = _graphCenterFor(leafId);
  const recentred = state.center !== center;
  state.center = center;

  // Reselecting an already-live graph tab (same canvas, loop still running):
  // hide the loading overlay (mount callback showed it) and skip the edge
  // re-fetch and node re-randomization below — nothing changed.
  // `kick` (not animFrame) marks a live render: a settled graph has no
  // pending frame but must still not be rebuilt on reselect.
  if (state.canvas === canvas && state.kick) {
    _leafEl(leafId, 'graph-loading')?.classList.add('hidden');
    if (recentred) {
      _applyGraphFilter(state);
      state.alpha = Math.max(state.alpha, 0.5);
      state.autoFit = true; // a different neighbourhood: the old camera is stale
    }
    _kickGraph(state);
    return;
  }

  if (state.animFrame) { cancelAnimationFrame(state.animFrame); state.animFrame = null; }
  const token = ++state.renderToken;
  state.canvas = canvas;
  state.container = container;

  // Outside the Tauri runtime (headless tests) there is no edge source — draw
  // an empty graph so the canvas still initialises without throwing.
  if (window.__TAURI__ && typeof api !== 'undefined' && api.getGraphEdges) {
    let fetchedEdges = [];
    try {
      const rows = await api.getGraphEdges();
      if (Array.isArray(rows)) fetchedEdges = rows;
    } catch (_e) {
      fetchedEdges = []; // transient; draw empty edge set
    }
    if (state.renderToken !== token || state.canvas !== canvas || !canvas.isConnected || container.classList.contains('hidden')) {
      return;
    }
    state.edges = fetchedEdges;
    // Batched tag fetch (§12): one round-trip populates this leaf's fileTags
    // map, consumed by _renderGraph's tag-coloring pass. A failure is non-fatal
    // — tag mode just renders every node via the folder fallback (no tags to
    // color by). Fetched per drawGraph so a watcher add/rename is reflected on
    // the next graph open, same cadence as the edge fetch above.
    if (api.getFileTags) {
      try {
        const rows = await api.getFileTags();
        if (state.renderToken !== token || state.canvas !== canvas || !canvas.isConnected || container.classList.contains('hidden')) {
          return;
        }
        const map = Object.create(null);
        if (Array.isArray(rows)) {
          for (const r of rows) if (r && r.path) map[r.path] = r.tags || [];
        }
        state.fileTags = map;
      } catch (_e) {
        if (state.renderToken !== token || state.canvas !== canvas || !canvas.isConnected || container.classList.contains('hidden')) {
          return;
        }
        state.fileTags = {}; // tag mode falls back to folder colors
      }
    }
  }
  if (state.renderToken !== token || state.canvas !== canvas || !canvas.isConnected || container.classList.contains('hidden')) {
    return;
  }
  // The fetch above (if any) has resolved: hide the loading overlay mount()
  // showed (view_mounts.js), so the canvas reads as "rendered" the instant
  // real nodes are drawn rather than staying indistinguishable from empty.
  _leafEl(leafId, 'graph-loading')?.classList.add('hidden');
  _renderGraph(state, canvas, container);
  _attachGraphInteractions(leafId, state);
}

// Paths within `depth` links of `center`, following links in both directions.
function _neighbourhood(edges, center, depth) {
  const seen = new Set([center]);
  let frontier = [center];
  for (let d = 0; d < depth && frontier.length; d++) {
    const from = new Set(frontier);
    frontier = [];
    for (const e of edges || []) {
      for (const [a, b] of [[e.source, e.target], [e.target, e.source]]) {
        if (from.has(a) && !seen.has(b)) { seen.add(b); frontier.push(b); }
      }
    }
  }
  return seen;
}

/// Recompute the active (filtered) node set + resolved edge pairs from the
/// current `state.nodes` and the active color mode's hidden set. A node is
/// hidden when its bucket in the ACTIVE mode is toggled off (folder mode →
/// `hiddenFolders`, tag mode → `hiddenTags`; a tagless node's bucket is null
/// and is never hidden by the tag filter). Hidden nodes drop from
/// `activeNodes` (the only set drawn/hit-tested/simulated) AND from edge
/// resolution, so a hidden bucket takes its links with it. `state.nodes`
/// keeps the full positioned set, so a filter toggle re-filters in place —
/// without re-randomizing positions (that only happens on a full _renderGraph
/// rebuild: initial draw, resize, re-enter). An edge is kept only if both
/// endpoints are visible AND unfiltered; dangling targets have no node and drop.
function _applyGraphFilter(state) {
  const hidden = state.colorMode === 'tag' ? state.hiddenTags : state.hiddenFolders;
  const bucketOf = state.colorMode === 'tag'
    ? (n => n.tag)              // tagless → null bucket, never hidden
    : (n => n.folder);
  const near = state.center ? _neighbourhood(state.edges, state.center, state.depth) : null;
  state.activeNodes = state.nodes.filter(n => {
    if (near && !near.has(n.path)) return false;
    if (state.revealed && !state.revealed.has(n.path)) return false;
    const b = bucketOf(n);
    return b === null || !hidden.has(b);
  });
  // Pre-sort by label priority (higher degree, then larger radius) so the rAF
  // loop doesn't re-sort identical order every frame — degree and radius only
  // change when nodes enter/leave the active set, not during physics simulation.
  state.activeNodes.sort((x, y) => (y.degree - x.degree) || (y.r - x.r));
  const byPath = {};
  for (const n of state.activeNodes) byPath[n.path] = n;
  const resolved = [];
  for (const e of (state.edges || [])) {
    const a = byPath[e.source];
    const b = byPath[e.target];
    if (a && b && a !== b) resolved.push({ a, b, w: e.weight || 1 });
  }
  state.resolvedEdges = resolved;
}

/// The base fill color for a node under the active color mode (§12). Tag mode:
/// a tagged node takes its tag color, a tagless node falls back to its folder
/// color (so untagged notes still group by folder, not go grey). Folder mode:
/// always the folder color (the pre-tag-coloring behavior). Isolated here so
/// the node fill, node stroke (via _lighten), and tooltip all agree on one
/// color per node — drift here would split a node's fill from its ring.
function _nodeColor(state, n) {
  // A matching group wins over the folder/tag palette.
  const group = _groupColor(n);
  if (group) return group;
  if (state.colorMode === 'tag' && n.tag && state.tagColors[n.tag]) {
    return state.tagColors[n.tag];
  }
  return state.folderColors[n.folder] || '#c04a27';
}

/// Synchronous canvas render using the current `state.edges`. The animation
/// loop lives here; it is cancelled by `_teardownGraph(leafId)` / a fresh
/// `drawGraph(leafId)` call when leaving/re-entering that leaf's graph tab.
function _renderGraph(state, canvas, container) {
  // Cancel any prior rAF chain before building a new one. Without this, a
  // filter-toggle / resize / re-draw call into _renderGraph spawns a SECOND
  // concurrent frame loop that double-applies physics — the old one was never
  // stopped. drawGraph() already does this on entry, but _renderGraph is also
  // called directly from graph/filters.js's row-click handler and from this
  // function's own re-entrancy path, so guard here too (idempotent + cheap).
  if (state.animFrame) { cancelAnimationFrame(state.animFrame); state.animFrame = null; }

  canvas.width  = container.clientWidth;
  canvas.height = container.clientHeight;
  const ctx = canvas.getContext('2d');
  // `let` (not `const`): the ResizeObserver below reassigns these and frame()
  // closes over them, so a resize re-sizes physics + hit-testing in place.
  let W = canvas.width, H = canvas.height;

  // Keep W/H (and the canvas backing store) in sync with the container. A prior
  // observer from an earlier _renderGraph call on this leaf must be dropped
  // first, or resizes fan out to multiple stale callbacks. The initial fire has
  // the size we just set, so it's a cheap no-op guarded by the equality check.
  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  if (typeof ResizeObserver !== 'undefined') {
    state.resizeObs = new ResizeObserver(() => {
      const nw = container.clientWidth, nh = container.clientHeight;
      if (!nw || !nh || (nw === W && nh === H)) return; // no real change
      canvas.width = nw; canvas.height = nh;
      W = nw; H = nh;
      // Re-heat so centering gravity re-settles the (kept) positions to the new
      // frame without snapping them; mirrors the filter-toggle re-heat.
      state.alpha = Math.max(state.alpha, 0.5);
      _kickGraph(state);
    });
    state.resizeObs.observe(container);
  }

  // Build nodes from vault files — but only those that are real markdown files.
  // `.canvas` files are kept too (they can be linked), everything else is noise.
  const files = VAULT.filter(f => f.type === 'file' && !_isExcluded(f.rel_path));

  // Node radius scales gently with the number of incoming edges (degree), so
  // hub notes read as bigger. Precompute target degree from the edge list.
  const degree = {};
  for (const e of (state.edges || [])) {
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
      // Nodes start at rest; the force sim (graph/physics.js) imparts velocity
      // from repulsion/spring/centering on the first tick. Drift velocity is
      // gone — linked notes now actually cluster instead of wandering randomly.
      vx: 0,
      vy: 0,
      name: f.name.replace('.md', '').replace('.canvas', ''),
      path: f.rel_path,
      folder: _folderOf(f.rel_path), // drives the fillStyle decision + legend
      // Primary tag (first, lowercased) for tag-coloring mode (§12). null for
      // tagless notes — _nodeColor then falls back to the folder color so an
      // untagged note still groups visually instead of going grey.
      tag: _primaryTagOf(state.fileTags[f.rel_path]),
      tags: state.fileTags[f.rel_path] || [], // group queries match any tag
      degree: d, // read directly by the tooltip's orphan check — no parallel map
      // 6–14 px depending on degree; unlinked notes stay small.
      r: 6 + Math.min(8, d * 2),
    };
  });
  state.nodes = nodes;

  // Folder → color. Recomputed each rebuild from the same VAULT order, so the
  // assignment is stable within a session (a folder keeps its color across
  // re-renders). Wiping + refilling rather than merging means a renamed/
  // deleted folder can't leave a stale color entry behind. Null-proto so a
  // folder named after an Object.prototype member (`toString`, `__proto__`)
  // stores/reads as a plain key.
  state.folderColors = _computeFolderColors(files, Object.create(null));
  // Tag → color (§12), same stability contract as folderColors. Computed from
  // the fileTags map (not VAULT) since only `.md` files carry tags; an
  // attachment's tags entry is absent and it simply has no tag bucket.
  state.tagColors = _computeTagColors(state.fileTags, Object.create(null));

  // Re-heat the force sim: nodes were just re-spawned on a ring, so let the
  // layout re-settle from scratch. This is the FULL-rebuild path (initial draw,
  // resize, re-enter). A folder-filter toggle does NOT come through here — it
  // calls _applyGraphFilter directly to keep the settled positions.
  state.alpha = 1.0;
  // New positions, so the previous camera means nothing: fit again.
  state.autoFit = true;

  // Resolve the active node set + edge pairs from the freshly-built nodes.
  _applyGraphFilter(state);

  // Warm up the layout before the first draw (see GRAPH_WARMUP_MS).
  const warmupEnd = performance.now() + GRAPH_WARMUP_MS;
  while (state.alpha > ALPHA_MIN && performance.now() < warmupEnd) {
    stepGraphPhysics(state.activeNodes, state.resolvedEdges, state.alpha, W, H);
    state.alpha *= state.alphaDecay;
  }

  function frame() {
    state.animFrame = null;

    // Advance the force-directed sim (graph/physics.js) while it's still hot.
    // Once alpha cools below ALPHA_MIN the sim is settled — skip physics and
    // stop rescheduling (see the end of frame()); interactions redraw on
    // demand through _kickGraph.
    if (state.alpha > ALPHA_MIN) {
      stepGraphPhysics(state.activeNodes, state.resolvedEdges, state.alpha, W, H);
      state.alpha *= state.alphaDecay;
    }

    const palette = _graphLabelPalette(state);
    ctx.font = palette.font;
    if (state.autoFit) _fitGraphView(state, ctx, canvas);

    ctx.clearRect(0, 0, W, H);

    // Apply the camera transform around the world draw. The physics above
    // operate on world coords; this save/restore is what makes pan/zoom a
    // layered view rather than a coordinate rewrite.
    ctx.save();
    ctx.translate(state.view.offsetX, state.view.offsetY);
    ctx.scale(state.view.scale, state.view.scale);

    // Draw real edges (from the metadata cache). Edge color tracks the SOURCE
    // node's color under the active mode (folder or tag, via _nodeColor), so a
    // hub in `Notes/` reads as purple-to-its-bucket even when the link spans
    // buckets. Alpha scales with weight (multi-link = stronger) and is dampened
    // overall so edges never outshout nodes.
    for (const { a, b, w } of state.resolvedEdges) {
      ctx.beginPath();
      ctx.moveTo(a.x, a.y);
      ctx.lineTo(b.x, b.y);
      ctx.strokeStyle = _withAlpha(_nodeColor(state, a), w > 1 ? 0.5 : 0.28);
      ctx.lineWidth = w > 1 ? 1.5 : 1;
      ctx.stroke();
    }

    // Draw the active (filtered) set only. Hidden buckets' nodes aren't drawn,
    // aren't hit-tested (_graphNodeAt reads activeNodes), and don't get edges
    // (resolvedEdges was built from the active set). Color comes from
    // _nodeColor (folder or tag under the active mode); linked notes use it at
    // full strength, orphans use it at reduced alpha so the bucket grouping
    // still reads but an unlinked note doesn't compete with its hub neighbours.
    state.activeNodes.forEach(n => {
      const base = _nodeColor(state, n);
      const linked = n.degree > 0;
      ctx.beginPath();
      ctx.arc(n.x, n.y, n.r, 0, Math.PI * 2);
      ctx.fillStyle = linked ? base : _withAlpha(base, 0.4);
      ctx.fill();
      ctx.strokeStyle = linked ? _lighten(base) : _withAlpha(base, 0.65);
      ctx.lineWidth = 1.5;
      ctx.stroke();
    });

    // Labels — a second pass, drawn in priority order (pre-sorted by
    // _applyGraphFilter so a hub node's label always claims its space before
    // a small orphan's). A label whose bbox overlaps an already-accepted one is
    // skipped outright rather than drawn on top, so nearby nodes never jumble
    // into unreadable overprinted text (e.g. "Untitled 1" over
    // "Daily Note 2026-07-10"). Cheap by construction: one array reused per
    // frame and each candidate is checked only against the boxes already
    // accepted this frame (typically a handful, not all nodes) — fine to run
    // every rAF tick alongside the O(n²) physics pass.  The sort only runs
    // in _applyGraphFilter when the active set changes, not every rAF frame.
    ctx.fillStyle = palette.color;
    ctx.strokeStyle = palette.halo;
    ctx.lineWidth = 3;
    ctx.lineJoin = 'round';
    ctx.font = palette.font;
    ctx.textAlign = 'center';
    const labelBoxes = [];
    for (const n of state.activeNodes) {
      const width = _graphLabelWidth(ctx, n);
      const labelY = n.y + n.r + 12;
      const box = { x1: n.x - width / 2, x2: n.x + width / 2, y1: labelY - 8, y2: labelY + 2 };
      let overlaps = false;
      for (const b of labelBoxes) {
        if (box.x1 < b.x2 && box.x2 > b.x1 && box.y1 < b.y2 && box.y2 > b.y1) {
          overlaps = true;
          break;
        }
      }
      if (overlaps) continue;
      labelBoxes.push(box);
      ctx.strokeText(n.name, n.x, labelY);
      ctx.fillText(n.name, n.x, labelY);
    }

    ctx.restore();
    // Keep animating only while the sim is hot. A settled graph idles with no
    // pending rAF; the last frame above already drew the final positions.
    if (state.alpha > ALPHA_MIN) schedule();
  }
  function schedule() {
    if (!state.animFrame) state.animFrame = requestAnimationFrame(frame);
  }
  state.kick = schedule;
  // Draw the first frame now rather than on the next animation frame: WebKit
  // suspends requestAnimationFrame in a background window, and the pane then
  // stayed blank until the window came to the front. frame() schedules the
  // rest of the settle animation itself while the sim is still hot.
  frame();
}

/// The theme's label color, halo color and font, re-read only when the theme
/// or color scheme changes (the key covers both).
function _graphLabelPalette(state) {
  const root = document.documentElement;
  const themeKey = `${root.dataset.theme || ''}|${root.className}`;
  if (!state._labelPalette || state._labelPaletteKey !== themeKey) {
    const cs = typeof getComputedStyle === 'function' ? getComputedStyle(root) : null;
    const color = (cs && cs.getPropertyValue('--graph-label').trim()) || 'rgba(220,221,222,0.75)';
    // The halo is the pane background, so a label stays readable over a node
    // that the layout settles under it (the label-label skip below does not
    // cover nodes).
    const halo = (cs && cs.getPropertyValue('--graph-bg').trim()) || '#0f0e0d';
    const fontUi = (cs && cs.getPropertyValue('--font-ui').trim()) || '-apple-system, sans-serif';
    state._labelPalette = { color, halo, font: `10px ${fontUi}` };
    state._labelPaletteKey = themeKey;
  }
  return state._labelPalette;
}

/// A node's label width in world px, measured with ctx's current font.
/// measureText is real work (layout+font metrics) and a node's name is
/// immutable for its lifetime, so the width is cached on the node.
function _graphLabelWidth(ctx, n) {
  if (n._labelWidth === undefined) n._labelWidth = ctx.measureText(n.name).width;
  return n._labelWidth;
}

/// Fit the camera to the active nodes, their circles and labels included.
/// Zoom is capped at GRAPH_FIT_MAX_SCALE so a tiny graph is not blown up, and
/// floored at the wheel's minimum so a later wheel-out does not jump inwards.
/// ctx must already carry the label font.
function _fitGraphView(state, ctx, canvas) {
  if (state.activeNodes.length === 0) return;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const n of state.activeNodes) {
    const half = Math.max(n.r, _graphLabelWidth(ctx, n) / 2);
    minX = Math.min(minX, n.x - half);
    maxX = Math.max(maxX, n.x + half);
    minY = Math.min(minY, n.y - n.r);
    maxY = Math.max(maxY, n.y + n.r + 14); // label baseline r+12, plus descent
  }
  _Camera.zoomToFit(state.view, canvas,
    { minX, minY, width: maxX - minX, height: maxY - minY },
    GRAPH_FIT_PADDING, { maxScale: GRAPH_FIT_MAX_SCALE });
}

/// Request one redraw of a leaf's graph (accepts the state object). Restarts
/// the loop if it went idle after settling; frame() keeps it running only while
/// alpha is hot. No-op for a torn-down leaf.
function _kickGraph(state) {
  if (state && state.kick) state.kick();
}

/// Redraw every live graph leaf. Called from _redrawThemedCanvases (themes.js)
/// so a theme/scheme change repaints idle graphs with the new label palette.
function _kickAllGraphs() {
  for (const s of graphState.values()) _kickGraph(s);
}

/// Tear down `leafId`'s graph tab: cancel its rAF loop, abort its interaction
/// listeners (one AbortController.abort() removes every addEventListener call
/// in _attachGraphInteractions), and drop its tooltip. Called by views.js from
/// the two spots that switch that leaf away from its graph tab. No-op if the
/// leaf never drew a graph (e.g. it's been showing a markdown tab all along).
function _teardownGraph(leafId) {
  const state = graphState.get(leafId);
  if (!state) return;
  state.renderToken++;
  if (state.animFrame) { cancelAnimationFrame(state.animFrame); state.animFrame = null; }
  state.kick = null;
  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  if (state.interactionCtl) { state.interactionCtl.abort(); state.interactionCtl = null; }
  if (state.tooltip && state.tooltip.isConnected) state.tooltip.remove();
  state.tooltip = null;
  // Hide the filters popover if it's open — it references this leaf's canvas
  // and would be orphaned once the tab switches away. Also drop the armed
  // document click-outside listener so it doesn't survive teardown holding a
  // ref to the now-detached panel.
  if (state.filtersPanel) state.filtersPanel.classList.add('hidden');
  if (state.filtersDismiss) { state.filtersDismiss(); state.filtersDismiss = null; }
  state.canvas = null;
  state.container = null;
}

/// Fully dispose a leaf's graph state on LEAF REMOVAL (pane close / tree
/// collapse): tear down the live rAF + listeners, then drop the Map entry so a
/// closed pane doesn't leak its node array / folder colors / filter state for
/// the session (leaf ids are monotonic and never reused). Distinct from the
/// bare _teardownGraph used on tab-type switches, which intentionally keeps the
/// entry so returning to the graph on the same leaf preserves camera/filters.
/// No-op if the leaf never drew a graph.
function disposeGraphLeaf(leafId) {
  _teardownGraph(leafId);
  graphState.delete(leafId);
}

// Replay the vault's growth: notes appear oldest first over about 10 seconds.
async function playGraphTimelapse(leafId) {
  const st = _graphStateFor(leafId);
  if (!st || !window.__TAURI__) return;
  const times = await api.getFileTimes().catch(() => null);
  if (!times) return;
  // After the await: two quick clicks both wait above, and each starts a replay.
  clearInterval(st.timelapse);
  const order = st.nodes.map(n => n.path)
    .sort((a, b) => (times[a] || 0) - (times[b] || 0));
  const step = Math.max(1, Math.ceil(order.length / 100));
  let shown = 0;
  st.revealed = new Set();
  const tick = () => {
    for (const path of order.slice(shown, shown + step)) st.revealed.add(path);
    shown += step;
    const done = shown >= order.length || !st.canvas?.isConnected;
    if (done) {
      clearInterval(timer);
      if (st.timelapse === timer) st.timelapse = null;
      st.revealed = null;
    }
    _applyGraphFilter(st);
    st.alpha = Math.max(st.alpha, 0.3);
    _kickGraph(st);
  };
  const timer = st.timelapse = setInterval(tick, 100);
  tick();
}
