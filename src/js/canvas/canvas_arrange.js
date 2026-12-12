/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas_arrange.js
   Align, distribute, justify, and pack-to-grid layout ops
   plus the floating Align submenu.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _canvasArrangeTargets(state) {
  const sel = state._selection ? Array.from(state._selection) : [];
  if (sel.length >= 2) {
    return { targets: sel, box: _Camera.computeNodeBounds(sel), inGroup: false };
  }
  if (sel.length === 1 && sel[0].type === 'group') {
    const grp = sel[0];
    const children = (state.model.nodes || []).filter(n => n !== grp && _canvasGroupContainsNode(grp, n));
    if (children.length < 1) return null;
    const pad = 20;
    const minX = grp.x + pad;
    const minY = grp.y + 32;
    const maxX = Math.max(minX + 40, grp.x + (grp.width || 400) - pad);
    const maxY = Math.max(minY + 40, grp.y + (grp.height || 300) - pad);
    return {
      targets: children,
      box: { minX, minY, maxX, maxY, width: maxX - minX, height: maxY - minY },
      inGroup: true,
    };
  }
  return null;
}

function _canvasArrangeNodes(leafId, state, op) {
  if (!state || state.readonly) return false;
  const info = _canvasArrangeTargets(state);
  if (!info || !info.box || info.targets.length === 0) return false;
  const { targets, box } = info;
  if (!op) return false;

  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);

  if (op === 'align-left' || op === 'left') {
    for (const n of targets) n.x = Math.round(box.minX);
  } else if (op === 'align-center' || op === 'center') {
    const cx = (box.minX + box.maxX) / 2;
    for (const n of targets) n.x = Math.round(cx - (n.width || 250) / 2);
  } else if (op === 'align-right' || op === 'right') {
    for (const n of targets) n.x = Math.round(box.maxX - (n.width || 250));
  } else if (op === 'align-top' || op === 'top') {
    for (const n of targets) n.y = Math.round(box.minY);
  } else if (op === 'align-middle' || op === 'middle') {
    const cy = (box.minY + box.maxY) / 2;
    for (const n of targets) n.y = Math.round(cy - (n.height || 60) / 2);
  } else if (op === 'align-bottom' || op === 'bottom') {
    for (const n of targets) n.y = Math.round(box.maxY - (n.height || 60));
  } else if (op === 'distribute-h' && targets.length >= 2) {
    const sorted = targets.slice().sort((a, b) => a.x - b.x);
    const totalW = sorted.reduce((acc, n) => acc + (n.width || 250), 0);
    const first = sorted[0];
    const last = sorted[sorted.length - 1];
    const span = (info.inGroup ? box.width : (last.x + (last.width || 250)) - first.x);
    const gap = sorted.length > 1 ? Math.max(8, (span - totalW) / (sorted.length - 1)) : 0;
    let curX = info.inGroup ? box.minX : first.x;
    for (const n of sorted) {
      n.x = Math.round(curX);
      curX += (n.width || 250) + gap;
    }
  } else if (op === 'distribute-v' && targets.length >= 2) {
    const sorted = targets.slice().sort((a, b) => a.y - b.y);
    const totalH = sorted.reduce((acc, n) => acc + (n.height || 60), 0);
    const first = sorted[0];
    const last = sorted[sorted.length - 1];
    const span = (info.inGroup ? box.height : (last.y + (last.height || 60)) - first.y);
    const gap = sorted.length > 1 ? Math.max(8, (span - totalH) / (sorted.length - 1)) : 0;
    let curY = info.inGroup ? box.minY : first.y;
    for (const n of sorted) {
      n.y = Math.round(curY);
      curY += (n.height || 60) + gap;
    }
  } else if (op === 'justify-w') {
    const targetW = info.inGroup
      ? Math.round(box.width)
      : Math.max(...targets.map(n => n.width || 250));
    for (const n of targets) {
      if (info.inGroup) n.x = Math.round(box.minX);
      n.width = Math.max(CANVAS_CONFIG.minContainerDimension, targetW);
    }
  } else if (op === 'justify-h') {
    const targetH = info.inGroup
      ? Math.round(box.height)
      : Math.max(...targets.map(n => n.height || 60));
    for (const n of targets) {
      if (info.inGroup) n.y = Math.round(box.minY);
      n.height = Math.max(CANVAS_CONFIG.minContainerDimension, targetH);
    }
  } else if (op === 'grid') {
    const gap = 24;
    const cols = Math.max(1, Math.ceil(Math.sqrt(targets.length)));
    const sorted = targets.slice().sort((a, b) => (a.y - b.y) || (a.x - b.x));
    const colW = new Array(cols).fill(0);
    const rowH = new Array(Math.ceil(sorted.length / cols)).fill(0);
    sorted.forEach((n, idx) => {
      const c = idx % cols;
      const r = Math.floor(idx / cols);
      colW[c] = Math.max(colW[c], n.width || 250);
      rowH[r] = Math.max(rowH[r], n.height || 60);
    });
    const colX = [];
    let accX = Math.round(box.minX);
    for (let c = 0; c < cols; c++) { colX.push(accX); accX += colW[c] + gap; }
    const rowY = [];
    let accY = Math.round(box.minY);
    for (let r = 0; r < rowH.length; r++) { rowY.push(accY); accY += rowH[r] + gap; }
    sorted.forEach((n, idx) => {
      n.x = colX[idx % cols];
      n.y = rowY[Math.floor(idx / cols)];
    });
  } else {
    return false;
  }

  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  drawCanvasScene(state);
  return true;
}

function _canvasAlignSelection(leafId, state, mode) {
  return _canvasArrangeNodes(leafId, state, mode);
}

const _CANVAS_ARRANGE_OPS = [
  ['align-left', 'Align left', 'L'],
  ['align-center', 'Align center', 'C'],
  ['align-right', 'Align right', 'R'],
  ['align-top', 'Align top', 'T'],
  ['align-middle', 'Align middle', 'M'],
  ['align-bottom', 'Align bottom', 'B'],
  ['distribute-h', 'Distribute horizontally', 'H'],
  ['distribute-v', 'Distribute vertically', 'V'],
  ['justify-w', 'Match widths', 'W'],
  ['justify-h', 'Match heights', 'E'],
  ['grid', 'Arrange as grid', 'G'],
];

function _openCanvasAlignSubmenu(leafId, state, menuEl) {
  const existing = menuEl.querySelector('.canvas-submenu');
  if (existing) { existing.remove(); return; }
  const sub = document.createElement('div');
  sub.className = 'canvas-submenu canvas-arrange-submenu';
  for (const [op, label, glyph] of _CANVAS_ARRANGE_OPS) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'canvas-control-item canvas-arrange-item';
    btn.title = _ct(`canvas.arrange_${op}`, label);
    btn.setAttribute('aria-label', btn.title);
    btn.dataset.arrangeOp = op;
    btn.textContent = glyph;
    btn.addEventListener('click', (e) => {
      e.stopPropagation();
      _canvasArrangeNodes(leafId, state, op);
    });
    sub.appendChild(btn);
  }
  menuEl.appendChild(sub);
}
