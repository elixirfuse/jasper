/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/render.js
   Draw primitives for the .canvas (JSONCanvas) view — EH-0007.

   Pure 2D-context drawing functions consumed by canvas.js's
   drawCanvasScene() frame orchestrator. text/file/link cards share one
   rounded-rect shell; file/link render as a labeled header for this first
   slice — rendering their actual embedded content (markdown, images) is a
   follow-on. Bezier edges mirror JSONCanvas's auto-side behavior (EH-0025's
   V5() helper): an edge with no explicit fromSide/toSide picks whichever
   side faces the other node.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Colors ──────────────────────────────────────────────
// JSONCanvas node/edge `color` is either a hex string or a 1-6 preset index
// (Obsidian's built-in palette). An empty/unrecognized value falls back to
// `fallback` rather than drawing in black, which would read as "broken".
const CANVAS_COLOR_PRESETS = {
  '1': '#e35b5b', '2': '#e0964f', '3': '#dcc23f',
  '4': '#5cb85c', '5': '#4fa7d1', '6': '#a06fd1',
};
function _canvasResolveColor(color, fallback) {
  if (!color) return fallback;
  if (color.startsWith('#')) return color;
  return CANVAS_COLOR_PRESETS[color] || fallback;
}

function _canvasBasename(path) {
  if (!path) return '';
  const parts = String(path).split('/');
  return parts[parts.length - 1] || path;
}

function _canvasTruncate(s, max) {
  if (!s) return '';
  return s.length > max ? `${s.slice(0, max - 1)}…` : s;
}

function _roundRect(ctx, x, y, w, h, r) {
  const rr = Math.max(0, Math.min(r, w / 2, h / 2));
  ctx.beginPath();
  ctx.moveTo(x + rr, y);
  ctx.arcTo(x + w, y, x + w, y + h, rr);
  ctx.arcTo(x + w, y + h, x, y + h, rr);
  ctx.arcTo(x, y + h, x, y, rr);
  ctx.arcTo(x, y, x + w, y, rr);
  ctx.closePath();
}

function _drawGroupNode(ctx, n) {
  const stroke = _canvasResolveColor(n.color, 'rgba(255,255,255,0.18)');
  ctx.save();
  _roundRect(ctx, n.x, n.y, n.width, n.height, 10);
  ctx.fillStyle = 'rgba(255,255,255,0.03)';
  ctx.fill();
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1.5;
  ctx.stroke();
  if (n.label) {
    ctx.fillStyle = stroke;
    ctx.font = '600 12px -apple-system, sans-serif';
    ctx.textAlign = 'left';
    ctx.textBaseline = 'bottom';
    ctx.fillText(n.label, n.x + 4, n.y - 4);
  }
  ctx.restore();
}

function _drawCanvasNode(ctx, n) {
  const accent = _canvasResolveColor(n.color, '#4c4f56');
  ctx.save();
  _roundRect(ctx, n.x, n.y, n.width, n.height, 6);
  ctx.fillStyle = '#1e1f22';
  ctx.fill();
  ctx.strokeStyle = accent;
  ctx.lineWidth = 1.5;
  ctx.stroke();
  ctx.clip();

  if (n.type === 'text') {
    ctx.fillStyle = 'rgba(220,221,222,0.9)';
    ctx.font = '12px -apple-system, sans-serif';
    ctx.textAlign = 'left';
    ctx.textBaseline = 'top';
    const pad = 10;
    _wrapText(ctx, n.text || '', n.x + pad, n.y + pad, n.width - pad * 2, 16);
  } else if (n.type === 'file') {
    _drawNodeHeader(ctx, n, accent, _canvasTruncate(_canvasBasename(n.file) || 'File', 40));
  } else if (n.type === 'link') {
    _drawNodeHeader(ctx, n, accent, _canvasTruncate(n.url || 'Link', 40));
  }
  ctx.restore();
}

function _drawNodeHeader(ctx, n, accent, label) {
  ctx.fillStyle = accent;
  ctx.fillRect(n.x, n.y, n.width, 24);
  ctx.fillStyle = '#0f1012';
  ctx.font = '600 12px -apple-system, sans-serif';
  ctx.textAlign = 'left';
  ctx.textBaseline = 'middle';
  ctx.fillText(label, n.x + 10, n.y + 12);
}

// Greedy word-wrap: breaks `text` into `maxWidth`-fitting lines starting at
// (x,y), each `lineHeight` apart. No clipping of its own — the caller's
// ctx.clip() (the card shell) keeps overflow lines from bleeding past the
// card edge rather than this function truncating line count.
function _wrapText(ctx, text, x, y, maxWidth, lineHeight) {
  const words = String(text).split(/\s+/).filter(Boolean);
  let line = '';
  let cy = y;
  for (const word of words) {
    const test = line ? `${line} ${word}` : word;
    if (line && ctx.measureText(test).width > maxWidth) {
      ctx.fillText(line, x, cy);
      line = word;
      cy += lineHeight;
    } else {
      line = test;
    }
  }
  if (line) ctx.fillText(line, x, cy);
}

// ── Bezier edges ────────────────────────────────────────
const CANVAS_SIDE_NORMALS = {
  top: { x: 0, y: -1 }, bottom: { x: 0, y: 1 },
  left: { x: -1, y: 0 }, right: { x: 1, y: 0 },
};

function _canvasAutoSide(from, to) {
  const dx = (to.x + to.width / 2) - (from.x + from.width / 2);
  const dy = (to.y + to.height / 2) - (from.y + from.height / 2);
  if (Math.abs(dx) > Math.abs(dy)) return dx > 0 ? 'right' : 'left';
  return dy > 0 ? 'bottom' : 'top';
}

function _canvasSidePoint(n, side) {
  switch (side) {
    case 'top': return { x: n.x + n.width / 2, y: n.y };
    case 'bottom': return { x: n.x + n.width / 2, y: n.y + n.height };
    case 'left': return { x: n.x, y: n.y + n.height / 2 };
    default: return { x: n.x + n.width, y: n.y + n.height / 2 }; // 'right'
  }
}

function _drawCanvasEdge(ctx, from, to, e) {
  const fromSide = e.fromSide || _canvasAutoSide(from, to);
  const toSide = e.toSide || _canvasAutoSide(to, from);
  const p1 = _canvasSidePoint(from, fromSide);
  const p2 = _canvasSidePoint(to, toSide);
  // Control-point reach scales with endpoint distance (clamped) so short
  // edges curve gently and long edges don't fishhook.
  const bend = Math.max(40, Math.min(120, Math.hypot(p2.x - p1.x, p2.y - p1.y) / 2));
  const n1 = CANVAS_SIDE_NORMALS[fromSide];
  const n2 = CANVAS_SIDE_NORMALS[toSide];
  const c1 = { x: p1.x + n1.x * bend, y: p1.y + n1.y * bend };
  const c2 = { x: p2.x + n2.x * bend, y: p2.y + n2.y * bend };

  const stroke = _canvasResolveColor(e.color, 'rgba(180,182,188,0.55)');
  ctx.save();
  ctx.strokeStyle = stroke;
  ctx.lineWidth = 1.5;
  ctx.beginPath();
  ctx.moveTo(p1.x, p1.y);
  ctx.bezierCurveTo(c1.x, c1.y, c2.x, c2.y, p2.x, p2.y);
  ctx.stroke();
  if (e.toEnd === 'arrow') _drawArrowhead(ctx, c2, p2, stroke);
  if (e.fromEnd === 'arrow') _drawArrowhead(ctx, c1, p1, stroke);
  // Edge label: draw text at the midpoint of the bezier.
  if (e.label) {
    const mx = (p1.x + p2.x + c1.x + c2.x) / 4;
    const my = (p1.y + p2.y + c1.y + c2.y) / 4;
    ctx.fillStyle = 'rgba(220,221,222,0.8)';
    ctx.font = '11px -apple-system, sans-serif';
    ctx.textAlign = 'center';
    ctx.textBaseline = 'middle';
    ctx.fillText(e.label, mx, my);
  }
  ctx.restore();
}

function _drawArrowhead(ctx, from, tip, color) {
  const angle = Math.atan2(tip.y - from.y, tip.x - from.x);
  const size = 8;
  ctx.save();
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(tip.x, tip.y);
  ctx.lineTo(tip.x - size * Math.cos(angle - Math.PI / 6), tip.y - size * Math.sin(angle - Math.PI / 6));
  ctx.lineTo(tip.x - size * Math.cos(angle + Math.PI / 6), tip.y - size * Math.sin(angle + Math.PI / 6));
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}
