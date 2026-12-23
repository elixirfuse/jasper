/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/geometry.js
   Pure geometry, color normalization, Bezier edge math, snapping,
   group containment, and Markdown subpath extraction for .canvas.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Obsidian JSON Canvas color presets ('1'..'6') and shared Canvas constants.
const CANVAS_COLOR_PRESETS = {
  '1': '#fb464c',
  '2': '#e9973f',
  '3': '#e0de71',
  '4': '#44cf6e',
  '5': '#53dfdd',
  '6': '#a882ff',
};

const CANVAS_CONFIG = {
  minScale: 0.1,
  maxScale: 4.0,
  minContainerDimension: 50,
  objectSnapDistance: 15,
  gridSpacing: 20,
  zoomBreakpoint: 0.25,
  defaultTextNode: { width: 250, height: 60 },
  defaultFileNode: { width: 400, height: 400 },
  defaultLinkNode: { width: 400, height: 320 },
  defaultGroupNode: { width: 400, height: 300 },
};

const CANVAS_ARROW_ROTATION = { top: '180', bottom: '0', left: '90', right: '270' };
const CANVAS_ARROW_POINTS = '0,0 6.5,10.4 -6.5,10.4';
const CANVAS_EDGE_ARROW_OFFSET = 7;

const _CANVAS_RGB_RE = /^\s*(\d{1,3})\s*,\s*(\d{1,3})\s*,\s*(\d{1,3})\s*$/;
const _CANVAS_HEX_RE = /^#(?:[0-9a-fA-F]{3}|[0-9a-fA-F]{4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/;

function _canvasNormalizeColor(raw) {
  if (typeof raw !== 'string') return '';
  const s = raw.trim();
  if (!s) return '';
  if (/^[1-6]$/.test(s)) return s;
  const rgb = _CANVAS_RGB_RE.exec(s);
  if (rgb) {
    const hex = [rgb[1], rgb[2], rgb[3]]
      .map(v => Math.max(0, Math.min(255, parseInt(v, 10))).toString(16).padStart(2, '0'))
      .join('');
    return `#${hex}`;
  }
  if (_CANVAS_HEX_RE.test(s)) return s;
  return '';
}

function _canvasResolveColor(color, fallback) {
  const norm = _canvasNormalizeColor(color);
  if (!norm) return fallback;
  if (norm.startsWith('#')) return norm;
  return CANVAS_COLOR_PRESETS[norm] || fallback;
}

function _canvasHexLuminance(hex) {
  const m = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})/.exec(String(hex || '').trim());
  if (!m) return null;
  let h = m[1];
  if (h.length === 3) h = h[0] + h[0] + h[1] + h[1] + h[2] + h[2];
  const r = parseInt(h.slice(0, 2), 16) / 255;
  const g = parseInt(h.slice(2, 4), 16) / 255;
  const b = parseInt(h.slice(4, 6), 16) / 255;
  const lin = c => (c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4));
  return 0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b);
}

function _canvasIsLightColor(hex) {
  const lum = _canvasHexLuminance(hex);
  return lum !== null && lum > 0.32;
}

function _contrastHeaderFg(bgHex, fallback) {
  const lum = _canvasHexLuminance(bgHex);
  if (lum === null) return fallback;
  return lum > 0.32 ? '#1f1d1a' : '#ffffff';
}

function _canvasBasename(path) {
  if (!path) return '';
  const parts = String(path).split('/');
  return parts[parts.length - 1] || String(path);
}

function _canvasFileExt(path) {
  const base = _canvasBasename(path);
  const dot = base.lastIndexOf('.');
  return dot > 0 ? base.slice(dot + 1).toLowerCase() : '';
}

function _canvasTruncate(s, max) {
  if (!s) return '';
  const str = String(s);
  return str.length > max ? `${str.slice(0, max - 1)}…` : str;
}

// Obsidian aspect-ratio-aware auto-side selector (mirrors cC()).
function _canvasAutoSide(from, to) {
  const fw = from.width || 250;
  const fh = from.height || 60;
  const tw = to.width || 250;
  const th = to.height || 60;
  const angle = Math.atan2((to.y + th / 2) - (from.y + fh / 2), (to.x + tw / 2) - (from.x + fw / 2));
  const diag = Math.atan2(fh, fw);
  if (angle > -diag && angle <= diag) return 'right';
  if (angle > diag && angle <= Math.PI - diag) return 'bottom';
  if (angle > Math.PI - diag || angle <= -(Math.PI - diag)) return 'left';
  return 'top';
}

function _canvasSidePoint(n, side) {
  const w = n.width || 0;
  const h = n.height || 0;
  switch (side) {
    case 'top': return { x: n.x + w / 2, y: n.y };
    case 'bottom': return { x: n.x + w / 2, y: n.y + h };
    case 'left': return { x: n.x, y: n.y + h / 2 };
    default: return { x: n.x + w, y: n.y + h / 2 };
  }
}

function _canvasOffsetPoint(pt, side, dist) {
  const d = dist == null ? CANVAS_EDGE_ARROW_OFFSET : dist;
  switch (side) {
    case 'top': return { x: pt.x, y: pt.y - d };
    case 'bottom': return { x: pt.x, y: pt.y + d };
    case 'left': return { x: pt.x - d, y: pt.y };
    default: return { x: pt.x + d, y: pt.y };
  }
}

function _canvasEdgeBezier(from, to, e) {
  const fromSide = e.fromSide || _canvasAutoSide(from, to);
  const toSide = e.toSide || _canvasAutoSide(to, from);
  const anchor1 = _canvasSidePoint(from, fromSide);
  const anchor2 = _canvasSidePoint(to, toSide);
  const p1 = _canvasOffsetPoint(anchor1, fromSide, CANVAS_EDGE_ARROW_OFFSET);
  const p2 = _canvasOffsetPoint(anchor2, toSide, CANVAS_EDGE_ARROW_OFFSET);
  const bend = Math.max(70, Math.min(150, Math.hypot(p2.x - p1.x, p2.y - p1.y) / 2));
  const c1 = _canvasOffsetPoint(p1, fromSide, bend);
  const c2 = _canvasOffsetPoint(p2, toSide, bend);
  let d = `M${p1.x},${p1.y} C${c1.x},${c1.y} ${c2.x},${c2.y} ${p2.x},${p2.y}`;
  if (e.fromEnd !== 'arrow') d = `M${anchor1.x} ${anchor1.y} L${p1.x} ${p1.y} ${d}`;
  if (e.toEnd !== 'arrow') d = `${d} M${p2.x} ${p2.y} L${anchor2.x} ${anchor2.y}`;
  const midpoint = {
    x: (p1.x + 3 * c1.x + 3 * c2.x + p2.x) / 8,
    y: (p1.y + 3 * c1.y + 3 * c2.y + p2.y) / 8,
  };
  return { fromSide, toSide, anchor1, anchor2, p1, p2, c1, c2, d, midpoint };
}

function _canvasGroupContainsNode(group, node) {
  if (!group || !node || group === node) return false;
  return group.x <= node.x
    && group.y <= node.y
    && (group.x + group.width) >= (node.x + node.width)
    && (group.y + group.height) >= (node.y + node.height);
}

function _canvasRectsOverlap(a, b) {
  return a.x <= b.x + b.width && a.x + a.width >= b.x
    && a.y <= b.y + b.height && a.y + a.height >= b.y;
}

// opts.edgesX / opts.edgesY name the edges that may snap ('start', 'center',
// 'end'; default all). A resize passes the edge being dragged, [] for an axis
// it leaves alone. The grid takes the first edge named.
function _canvasSnapPosition(rect, otherNodes, opts) {
  const o = opts || {};
  const snapDist = o.objectSnapDistance != null ? o.objectSnapDistance : CANVAS_CONFIG.objectSnapDistance;
  const grid = o.gridSpacing || CANVAS_CONFIG.gridSpacing;
  const pick = (edges, start, size) => (edges || ['start', 'center', 'end'])
    .map(e => start + (e === 'end' ? size : (e === 'center' ? size / 2 : 0)));
  const srcX = pick(o.edgesX, rect.x, rect.width);
  const srcY = pick(o.edgesY, rect.y, rect.height);

  let bestX = null;
  let bestY = null;
  for (const n of otherNodes || []) {
    const tx = [n.x, n.x + n.width / 2, n.x + n.width];
    const ty = [n.y, n.y + n.height / 2, n.y + n.height];
    for (const sx of srcX) {
      for (const target of tx) {
        const delta = target - sx;
        if (Math.abs(delta) <= snapDist && (!bestX || Math.abs(delta) < Math.abs(bestX.delta))) {
          bestX = {
            delta,
            pos: target,
            from: Math.min(rect.y, n.y),
            to: Math.max(rect.y + rect.height, n.y + n.height),
          };
        }
      }
    }
    for (const sy of srcY) {
      for (const target of ty) {
        const delta = target - sy;
        if (Math.abs(delta) <= snapDist && (!bestY || Math.abs(delta) < Math.abs(bestY.delta))) {
          bestY = {
            delta,
            pos: target,
            from: Math.min(rect.x, n.x),
            to: Math.max(rect.x + rect.width, n.x + n.width),
          };
        }
      }
    }
  }

  let dx = bestX ? bestX.delta : 0;
  let dy = bestY ? bestY.delta : 0;
  if (o.snapToGrid) {
    if (!bestX && srcX.length) dx = Math.round(srcX[0] / grid) * grid - srcX[0];
    if (!bestY && srcY.length) dy = Math.round(srcY[0] / grid) * grid - srcY[0];
  }

  const guides = [];
  if (bestX) guides.push({ axis: 'x', pos: bestX.pos, from: bestX.from, to: bestX.to });
  if (bestY) guides.push({ axis: 'y', pos: bestY.pos, from: bestY.from, to: bestY.to });
  return { dx, dy, guides };
}

function _canvasNearestConnectionSide(worldPt, nodes, excludeNode, snapDist) {
  const limit = snapDist != null ? snapDist : CANVAS_CONFIG.objectSnapDistance;
  let best = null;
  let bestDist = Infinity;
  const sides = ['top', 'right', 'bottom', 'left'];
  for (const n of nodes || []) {
    if (!n || n === excludeNode) continue;
    if (excludeNode && n.type === 'group' && _canvasGroupContainsNode(n, excludeNode)) continue;
    if (excludeNode && excludeNode.type === 'group' && _canvasGroupContainsNode(excludeNode, n)) continue;
    const expanded = worldPt.x >= n.x - limit && worldPt.x <= n.x + n.width + limit
      && worldPt.y >= n.y - limit && worldPt.y <= n.y + n.height + limit;
    if (!expanded) continue;
    for (const side of sides) {
      const pt = _canvasSidePoint(n, side);
      const dist = Math.hypot(worldPt.x - pt.x, worldPt.y - pt.y);
      if (dist <= limit) return { node: n, side, point: pt };
      if (dist < bestDist) {
        bestDist = dist;
        best = { node: n, side, point: pt };
      }
    }
  }
  return best;
}

// `# Title ##` -> { level: 1, title: 'Title' }, or null. A linear scan: the
// regex it replaces (`^(#{1,6})\s+(.+?)\s*#*$`) backtracked quadratically
// on a long run of spaces inside one heading line.
function _canvasParseHeading(line) {
  let level = 0;
  while (level < line.length && line[level] === '#') level++;
  if (level < 1 || level > 6 || !/\s/.test(line[level] || '')) return null;
  const rest = line.slice(level).trim();
  if (!rest) return null;
  let end = rest.length;
  while (end > 0 && rest[end - 1] === '#') end--;
  const title = rest.slice(0, end).trim();
  // `# #`: the regex kept at least one character as the title.
  return { level, title: title || rest[0] };
}

// Extract `#Heading` or `#^blockId` section from Markdown for file-node subpath embeds.
function _canvasExtractSubpath(markdown, subpath) {
  if (typeof markdown !== 'string' || !subpath) return markdown || '';
  const clean = String(subpath).trim().replace(/^#/, '');
  if (!clean) return markdown;
  const lines = markdown.split(/\r?\n/);

  if (clean.startsWith('^')) {
    const targetId = clean.slice(1).trim();
    if (!targetId) return markdown;
    const esc = targetId.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
    const idRe = new RegExp(`(?:^|\\s)\\^${esc}\\s*$`);
    const idx = lines.findIndex(line => idRe.test(line));
    if (idx < 0) return markdown;
    let start = idx;
    let end = idx;
    while (start > 0 && lines[start - 1].trim() !== '' && !/^#{1,6}\s/.test(lines[start - 1])) start--;
    while (end + 1 < lines.length && lines[end + 1].trim() !== '' && !/^#{1,6}\s/.test(lines[end + 1])) end++;
    return lines.slice(start, end + 1).join('\n');
  }

  const want = clean.toLowerCase();
  let inFence = false;
  let startIdx = -1;
  let startLevel = 0;
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s*(?:```|~~~)/.test(line)) { inFence = !inFence; continue; }
    if (inFence) continue;
    const h = _canvasParseHeading(line);
    if (!h) continue;
    const level = h.level;
    const title = h.title.toLowerCase();
    if (startIdx < 0) {
      if (title === want) { startIdx = i; startLevel = level; }
    } else if (level <= startLevel) {
      return lines.slice(startIdx, i).join('\n');
    }
  }
  return startIdx >= 0 ? lines.slice(startIdx).join('\n') : markdown;
}
