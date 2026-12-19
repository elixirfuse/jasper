/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_parser.js
   .canvas (JSONCanvas) parsing and validation logic.
   Preserves unknown root/node/edge fields for Obsidian-parity
   forward-compatible round-tripping.
   ═══════════════════════════════════════════════════════ */

'use strict';

// JSONCanvas 1.0 node types Jasper knows how to render (text/file/link/group).
// Anything else is a forward-compat unknown type and its node is dropped,
// matching Obsidian's importData behavior.
const CANVAS_NODE_TYPES = new Set(['text', 'file', 'link', 'group']);

// Edge endpoint side/end enums (JSONCanvas spec).
const CANVAS_EDGE_SIDES = new Set(['top', 'right', 'bottom', 'left']);
const CANVAS_EDGE_ENDS = new Set(['none', 'arrow']);
const CANVAS_GROUP_BG_STYLES = new Set(['cover', 'ratio', 'repeat']);

const CANVAS_DEFAULT_WIDTH = 250;
const CANVAS_DEFAULT_HEIGHT = 60;

const _CANVAS_COMMON_NODE_KEYS = new Set(['id', 'type', 'x', 'y', 'width', 'height', 'color']);
const _CANVAS_TYPE_NODE_KEYS = {
  text: new Set(['text']),
  file: new Set(['file', 'subpath']),
  link: new Set(['url']),
  group: new Set(['label', 'background', 'backgroundStyle']),
};
const _CANVAS_EDGE_KEYS = new Set([
  'id', 'fromNode', 'toNode', 'fromSide', 'toSide', 'fromEnd', 'toEnd', 'color', 'label',
]);

class CanvasParseError extends Error {
  constructor(message) {
    super(message);
    this.name = 'CanvasParseError';
  }
}

function _collectExtraKeys(obj, knownA, knownB) {
  let extra = null;
  for (const k of Object.keys(obj)) {
    if (knownA && knownA.has(k)) continue;
    if (knownB && knownB.has(k)) continue;
    if (!extra) extra = {};
    extra[k] = obj[k];
  }
  return extra;
}

function _normalizeColorField(raw) {
  if (typeof raw !== 'string') return null;
  if (typeof _canvasNormalizeColor === 'function') {
    const norm = _canvasNormalizeColor(raw);
    return norm || null;
  }
  const s = raw.trim();
  return s || null;
}

const CANVAS_MAX_NODES = 5000;
const CANVAS_MAX_EDGES = 10000;

// Parses raw .canvas file text (JSON) into { nodes, edges, _extra? }.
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
  if (rawNodes.length > CANVAS_MAX_NODES) {
    throw new CanvasParseError(`Canvas has too many nodes (${rawNodes.length}, max ${CANVAS_MAX_NODES})`);
  }
  if (rawEdges.length > CANVAS_MAX_EDGES) {
    throw new CanvasParseError(`Canvas has too many edges (${rawEdges.length}, max ${CANVAS_MAX_EDGES})`);
  }

  const nodes = [];
  const nodeIds = new Set();
  for (let i = 0; i < rawNodes.length; i++) {
    const node = _normalizeCanvasNode(rawNodes[i], i);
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

  const model = { nodes, edges };
  const rootExtra = _collectExtraKeys(raw, new Set(['nodes', 'edges']));
  if (rootExtra) model._extra = rootExtra;
  return model;
}

function _normalizeCanvasNode(n, orderIndex) {
  if (!n || typeof n !== 'object' || Array.isArray(n)) return null;
  if (typeof n.id !== 'string' || n.id.length === 0) return null;
  if (typeof n.type !== 'string' || !CANVAS_NODE_TYPES.has(n.type)) return null;

  const node = {
    id: n.id,
    type: n.type,
    x: _finiteOr(n.x, 0),
    y: _finiteOr(n.y, 0),
    width: _finitePositiveOr(n.width, CANVAS_DEFAULT_WIDTH),
    height: _finitePositiveOr(n.height, CANVAS_DEFAULT_HEIGHT),
    color: _normalizeColorField(n.color),
  };

  switch (n.type) {
    case 'text':
      node.text = typeof n.text === 'string' ? n.text : '';
      break;
    case 'file':
      node.file = typeof n.file === 'string' ? n.file : '';
      node.subpath = typeof n.subpath === 'string' && n.subpath.length > 0 ? n.subpath : null;
      break;
    case 'link':
      node.url = typeof n.url === 'string' ? n.url : '';
      break;
    case 'group':
      node.label = typeof n.label === 'string' ? n.label : '';
      node.background = typeof n.background === 'string' && n.background.length > 0 ? n.background : null;
      node.backgroundStyle = typeof n.backgroundStyle === 'string' && CANVAS_GROUP_BG_STYLES.has(n.backgroundStyle)
        ? n.backgroundStyle
        : null;
      break;
  }

  const extra = _collectExtraKeys(n, _CANVAS_COMMON_NODE_KEYS, _CANVAS_TYPE_NODE_KEYS[n.type]);
  if (extra) node._extra = extra;
  if (typeof orderIndex === 'number') node._zIndex = orderIndex + 1;
  return node;
}

function _normalizeCanvasEdge(e, nodeIds) {
  if (!e || typeof e !== 'object' || Array.isArray(e)) return null;
  if (typeof e.id !== 'string' || e.id.length === 0) return null;
  if (typeof e.fromNode !== 'string' || !nodeIds.has(e.fromNode)) return null;
  if (typeof e.toNode !== 'string' || !nodeIds.has(e.toNode)) return null;

  const edge = {
    id: e.id,
    fromNode: e.fromNode,
    toNode: e.toNode,
    fromSide: CANVAS_EDGE_SIDES.has(e.fromSide) ? e.fromSide : undefined,
    toSide: CANVAS_EDGE_SIDES.has(e.toSide) ? e.toSide : undefined,
    fromEnd: CANVAS_EDGE_ENDS.has(e.fromEnd) ? e.fromEnd : 'none',
    toEnd: CANVAS_EDGE_ENDS.has(e.toEnd) ? e.toEnd : 'arrow',
    color: _normalizeColorField(e.color),
    label: typeof e.label === 'string' && e.label.length > 0 ? e.label : null,
  };

  const extra = _collectExtraKeys(e, _CANVAS_EDGE_KEYS);
  if (extra) edge._extra = extra;
  return edge;
}

function _finiteOr(v, fallback) {
  return typeof v === 'number' && Number.isFinite(v) ? v : fallback;
}

function _finitePositiveOr(v, fallback) {
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : fallback;
}
