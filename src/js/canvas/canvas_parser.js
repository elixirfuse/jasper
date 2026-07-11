/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_parser.js
   .canvas (JSONCanvas) parsing and validation logic.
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
