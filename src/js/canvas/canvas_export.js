/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas_export.js
   2D offscreen canvas renderer for HD PNG export.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _drawExportArrowhead(ctx, anchor, side, color) {
  const deg = parseFloat(CANVAS_ARROW_ROTATION[side] || '0');
  ctx.save();
  ctx.translate(anchor.x, anchor.y);
  ctx.rotate((deg * Math.PI) / 180);
  ctx.fillStyle = color;
  ctx.beginPath();
  ctx.moveTo(0, 0);
  ctx.lineTo(6.5, 10.4);
  ctx.lineTo(-6.5, 10.4);
  ctx.closePath();
  ctx.fill();
  ctx.restore();
}

function _drawExportWrappedText(ctx, text, x, y, maxW, maxH, lineH) {
  const paras = String(text || '').split(/\r?\n/);
  let cy = y;
  let count = 0;
  for (const para of paras) {
    if (cy + lineH > y + maxH) break;
    const words = para.split(/\s+/).filter(Boolean);
    if (!words.length) { cy += lineH; continue; }
    let line = '';
    for (const w of words) {
      const cand = line ? `${line} ${w}` : w;
      if (line && ctx.measureText(cand).width > maxW) {
        ctx.fillText(line, x, cy);
        count++;
        cy += lineH;
        if (cy + lineH > y + maxH) return count;
        line = w;
      } else {
        line = cand;
      }
    }
    if (line) { ctx.fillText(line, x, cy); count++; cy += lineH; }
  }
  return count;
}

// The cards' own <img> elements load from `jasper-vault:`, another origin than
// the page: drawing one taints the canvas and toDataURL then throws. So the
// pixels come from the file's bytes. An image that cannot be read or decoded
// here (SVG) is left out, and its card shows the file name.
async function _loadExportBitmaps(model) {
  const bitmaps = new Map();
  if (typeof api === 'undefined' || typeof api.readFileBinary !== 'function' || typeof createImageBitmap !== 'function') return bitmaps;
  for (const n of model.nodes) {
    if (n.type !== 'file' || !_CANVAS_IMG_EXTS.has(_canvasFileExt(n.file))) continue;
    const entry = _canvasResolveVaultFile(n.file);
    try {
      const bytes = await api.readFileBinary(entry ? entry.rel_path : n.file);
      bitmaps.set(n.id, await createImageBitmap(new Blob([bytes])));
    } catch (_e) { /* the file name is drawn instead */ }
  }
  return bitmaps;
}

function _renderCanvasTo2DContext(ctx, stateOrModel, bounds, padding, bitmaps) {
  const model = stateOrModel && stateOrModel.model ? stateOrModel.model : stateOrModel;
  const cs = typeof getComputedStyle === 'function' ? getComputedStyle(document.documentElement) : null;
  const tok = (k, fb) => (cs ? cs.getPropertyValue(k).trim() : '') || fb;
  const bg = tok('--canvas-bg', '#11100f');
  const cardBg = tok('--canvas-card-bg', '#211f1d');
  const cardBorder = tok('--canvas-card-border', '#4a453f');
  const groupFill = tok('--canvas-group-fill', 'rgba(255,255,255,0.03)');
  const groupStroke = tok('--canvas-group-stroke', 'rgba(255,255,255,0.2)');
  const edgeColor = tok('--canvas-edge', 'rgba(180,182,188,0.55)');
  const textColor = tok('--text', '#efece7');
  const fontUi = tok('--font-ui', '-apple-system, sans-serif');

  ctx.fillStyle = bg;
  ctx.fillRect(0, 0, ctx.canvas.width, ctx.canvas.height);
  ctx.save();
  ctx.translate(padding - bounds.minX, padding - bounds.minY);

  const byId = Object.create(null);
  for (const n of model.nodes) byId[n.id] = n;

  for (const n of model.nodes) {
    if (n.type !== 'group') continue;
    const stroke = _canvasResolveColor(n.color, groupStroke);
    ctx.fillStyle = groupFill;
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.roundRect(n.x, n.y, n.width, n.height, 8);
    ctx.fill();
    ctx.stroke();
    if (n.label) {
      ctx.fillStyle = stroke;
      ctx.font = `600 14px ${fontUi}`;
      ctx.textBaseline = 'bottom';
      ctx.fillText(n.label, n.x + 6, n.y - 6);
    }
  }

  for (const e of model.edges) {
    const a = byId[e.fromNode], b = byId[e.toNode];
    if (!a || !b) continue;
    const bez = _canvasEdgeBezier(a, b, e);
    const stroke = _canvasResolveColor(e.color, edgeColor);
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 2;
    ctx.stroke(new Path2D(bez.d));
    if (e.fromEnd === 'arrow') _drawExportArrowhead(ctx, bez.anchor1, bez.fromSide, stroke);
    if (e.toEnd === 'arrow') _drawExportArrowhead(ctx, bez.anchor2, bez.toSide, stroke);
    if (e.label) {
      ctx.fillStyle = textColor;
      ctx.font = `12px ${fontUi}`;
      ctx.textAlign = 'center';
      ctx.textBaseline = 'middle';
      ctx.fillText(e.label, bez.midpoint.x, bez.midpoint.y);
    }
  }

  for (const n of model.nodes) {
    if (n.type === 'group') continue;
    ctx.save();
    ctx.fillStyle = cardBg;
    ctx.strokeStyle = _canvasResolveColor(n.color, cardBorder);
    ctx.lineWidth = 2;
    ctx.beginPath();
    ctx.roundRect(n.x, n.y, n.width, n.height, 6);
    ctx.fill();
    ctx.stroke();
    ctx.clip();

    const img = bitmaps ? bitmaps.get(n.id) : null;
    if (img) {
      const s = Math.min(n.width / img.width, n.height / img.height);
      const dw = img.width * s, dh = img.height * s;
      ctx.drawImage(img, n.x + (n.width - dw) / 2, n.y + (n.height - dh) / 2, dw, dh);
    } else {
      ctx.fillStyle = textColor;
      ctx.font = `13px ${fontUi}`;
      ctx.textAlign = 'left';
      ctx.textBaseline = 'top';
      const label = n.type === 'text' ? (n.text || '') : (n.type === 'file' ? _canvasBasename(n.file) : (n.url || ''));
      _drawExportWrappedText(ctx, label, n.x + 12, n.y + 12, Math.max(10, n.width - 24), Math.max(16, n.height - 20), 18);
    }
    ctx.restore();
  }
  ctx.restore();
}

async function exportCanvasPng(leafId, filename) {
  const state = _canvasStateFor(leafId);
  if (!state || !state.model) return;
  const bitmaps = await _loadExportBitmaps(state.model);
  const bounds = _Camera.computeNodeBounds(state.model.nodes) || { minX: 0, minY: 0, width: 800, height: 600 };
  const pad = 40;
  const scale = 2;
  const w = Math.max(100, Math.round(bounds.width + pad * 2));
  const h = Math.max(100, Math.round(bounds.height + pad * 2));
  const offscreen = document.createElement('canvas');
  offscreen.width = w * scale;
  offscreen.height = h * scale;
  const ctx = offscreen.getContext('2d');
  if (!ctx) return;
  ctx.scale(scale, scale);
  _renderCanvasTo2DContext(ctx, state, bounds, pad, bitmaps);
  const url = offscreen.toDataURL('image/png');
  // A board past the platform's canvas size limit gives `data:,`.
  if (!url.startsWith('data:image/png')) throw new Error('canvas too large to export');
  const a = document.createElement('a');
  a.download = filename || 'canvas.png';
  a.href = url;
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
}
