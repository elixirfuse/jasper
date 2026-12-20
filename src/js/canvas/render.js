/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/render.js
   DOM + SVG scene renderer for .canvas (JSON Canvas 1.0):
   memoized DOM sync, shared interaction layer, & viewport culling.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CANVAS_SVG_NS = 'http://www.w3.org/2000/svg';
const _CULL_NODE_THRESHOLD = 40;
const _MAX_ATTACH_PER_FRAME = 12;

function _svgEl(tag, attrs, cls) {
  const el = document.createElementNS(_CANVAS_SVG_NS, tag);
  if (cls) el.setAttribute('class', cls);
  if (attrs) {
    for (const [k, v] of Object.entries(attrs)) el.setAttribute(k, String(v));
  }
  return el;
}

function _applyCanvasColorClasses(el, color) {
  if (!el) return;
  const key = color || '';
  if (el._lastColorKey === key) return;
  el._lastColorKey = key;
  for (const cls of Array.from(el.classList)) {
    if (cls.startsWith('mod-canvas-color')) el.classList.remove(cls);
  }
  el.style.removeProperty('--canvas-color');
  const norm = _canvasNormalizeColor(key);
  el.classList.toggle('is-themed', !!norm);
  if (!norm) return;
  if (/^[1-6]$/.test(norm)) {
    el.classList.add(`mod-canvas-color-${norm}`);
  } else {
    el.classList.add('mod-canvas-color-custom');
    el.style.setProperty('--canvas-color', norm);
  }
}

function _canvasViewportWorldBBox(state, margin) {
  const wrapper = state && state.wrapperEl;
  if (!wrapper || wrapper.clientWidth <= 0 || wrapper.clientHeight <= 0) return null;
  const s = state.view.scale || 1;
  const ox = state.view.offsetX || 0;
  const oy = state.view.offsetY || 0;
  const m = margin || 0;
  return {
    minX: (-ox - m) / s,
    minY: (-oy - m) / s,
    maxX: (wrapper.clientWidth - ox + m) / s,
    maxY: (wrapper.clientHeight - oy + m) / s,
  };
}

function _boxIntersectsBBox(b, n) {
  const w = n.width || 250, h = n.height || 60;
  return n.x <= b.maxX && n.x + w >= b.minX && n.y <= b.maxY && n.y + h >= b.minY;
}

function _buildSharedInteractionLayer() {
  const layerEl = document.createElement('div');
  layerEl.className = 'canvas-node-interaction-layer hidden';
  for (const dir of ['top', 'right', 'bottom', 'left', 'topright', 'bottomright', 'bottomleft', 'topleft']) {
    const res = document.createElement('div');
    res.className = 'canvas-node-resizer';
    res.dataset.resize = dir;
    layerEl.appendChild(res);
  }
  for (const side of ['top', 'right', 'bottom', 'left']) {
    const pt = document.createElement('div');
    pt.className = 'canvas-node-connection-point';
    pt.dataset.side = side;
    layerEl.appendChild(pt);
  }
  return layerEl;
}

function _ensureCanvasDom(state) {
  const wrapper = state.wrapperEl;
  if (!wrapper) return;
  wrapper.classList.add('canvas-wrapper');
  wrapper.setAttribute('role', 'region');
  wrapper.setAttribute('aria-label', _ct('canvas.aria_label', 'Canvas'));
  wrapper.tabIndex = -1;
  if (state._domReady && state.canvasEl && state.canvasEl.parentNode === wrapper) return;

  wrapper.textContent = '';
  const patId = `canvas-dots-${String(state.leafId || 'default').replace(/[^a-zA-Z0-9_-]/g, '_')}`;

  const bgSvg = _svgEl('svg', null, 'canvas-background');
  const pattern = _svgEl('pattern', { id: patId, patternUnits: 'userSpaceOnUse', width: '20', height: '20' });
  const dot = _svgEl('circle', { cx: '1', cy: '1', r: '1' });
  pattern.appendChild(dot);
  bgSvg.appendChild(pattern);
  bgSvg.appendChild(_svgEl('rect', { x: '0', y: '0', width: '100%', height: '100%', fill: `url(#${patId})` }));
  wrapper.appendChild(bgSvg);

  const canvasEl = document.createElement('div');
  canvasEl.className = 'canvas';
  const linesSvg = _svgEl('svg', null, 'canvas-edges canvas-edges-lines');
  const endsSvg = _svgEl('svg', null, 'canvas-edges canvas-edges-ends');
  const snapsSvg = _svgEl('svg', null, 'canvas-snaps');
  const edgeLabelsEl = document.createElement('div');
  edgeLabelsEl.className = 'canvas-edge-labels';
  const marqueeEl = document.createElement('div');
  marqueeEl.className = 'canvas-selection hidden';
  const groupSelEl = document.createElement('div');
  groupSelEl.className = 'canvas-selection mod-group-selection hidden';
  const interactionLayerEl = _buildSharedInteractionLayer();

  canvasEl.appendChild(linesSvg);
  canvasEl.appendChild(endsSvg);
  canvasEl.appendChild(snapsSvg);
  canvasEl.appendChild(edgeLabelsEl);
  canvasEl.appendChild(marqueeEl);
  canvasEl.appendChild(groupSelEl);
  canvasEl.appendChild(interactionLayerEl);
  wrapper.appendChild(canvasEl);

  const menuContainer = document.createElement('div');
  menuContainer.className = 'canvas-menu-container hidden';
  wrapper.appendChild(menuContainer);

  state.bgPatternEl = pattern;
  state.bgDotEl = dot;
  state.canvasEl = canvasEl;
  state.edgeLinesSvg = linesSvg;
  state.edgeEndsSvg = endsSvg;
  state.snapsSvg = snapsSvg;
  state.edgeLabelsEl = edgeLabelsEl;
  state.marqueeEl = marqueeEl;
  state.groupSelEl = groupSelEl;
  state.interactionLayerEl = interactionLayerEl;
  state.menuContainerEl = menuContainer;
  state._nodeEls = new Map();
  state._edgeEls = new Map();
  state._domReady = true;

  if (typeof _buildCanvasChrome === 'function') _buildCanvasChrome(state.leafId, state);
}

function _syncCanvasViewport(state) {
  const wrapper = state.wrapperEl;
  if (!wrapper || !state.canvasEl) return;
  const scale = state.view.scale || 1;
  const ox = state.view.offsetX || 0;
  const oy = state.view.offsetY || 0;
  state.canvasEl.style.transform = `translate(${ox}px, ${oy}px) scale(${scale})`;
  wrapper.style.setProperty('--zoom-multiplier', String(Math.max(1, 1 / scale)));
  wrapper.classList.toggle('mod-readonly', !!state.readonly);

  if (state.bgPatternEl && state.bgDotEl) {
    let step = CANVAS_CONFIG.gridSpacing * scale;
    while (step < 10) step *= 2;
    const r = Math.max(0.75, Math.min(1.5, scale));
    state.bgPatternEl.setAttribute('width', String(step));
    state.bgPatternEl.setAttribute('height', String(step));
    state.bgPatternEl.setAttribute('x', String(((ox % step) + step) % step));
    state.bgPatternEl.setAttribute('y', String(((oy % step) + step) % step));
    state.bgDotEl.setAttribute('cx', String(r));
    state.bgDotEl.setAttribute('cy', String(r));
    state.bgDotEl.setAttribute('r', String(r));
  }
}

function _createCanvasNodeEl(node) {
  const nodeEl = document.createElement('div');
  nodeEl.className = 'canvas-node';
  if (node.type === 'group') nodeEl.classList.add('canvas-node-group');
  nodeEl.dataset.nodeId = node.id;
  nodeEl.dataset.nodeType = node.type;

  const containerEl = document.createElement('div');
  containerEl.className = 'canvas-node-container';
  const contentEl = document.createElement('div');
  contentEl.className = 'canvas-node-content';
  const placeholderEl = document.createElement('div');
  placeholderEl.className = 'canvas-node-placeholder';
  const blockerEl = document.createElement('div');
  blockerEl.className = 'canvas-node-content-blocker';
  containerEl.appendChild(contentEl);
  containerEl.appendChild(placeholderEl);
  containerEl.appendChild(blockerEl);
  nodeEl.appendChild(containerEl);
  return nodeEl;
}

function _syncCanvasNodes(state, opts) {
  const canvasEl = state.canvasEl;
  if (!canvasEl) return;
  const nodes = (state.model && state.model.nodes) || [];
  const nodeEls = state._nodeEls;
  const liveIds = state._nodeById && state._nodeById.size === nodes.length
    ? state._nodeById
    : new Set(nodes.map(n => n.id));

  for (const [id, el] of nodeEls) {
    if (!liveIds.has(id)) {
      if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(el);
      el.remove();
      nodeEls.delete(id);
    }
  }

  const sel = state._selection;
  const scale = state.view.scale || 1;
  const singleSelected = sel && sel.size === 1;
  const vpBox = nodes.length > _CULL_NODE_THRESHOLD ? _canvasViewportWorldBBox(state, 220) : null;
  const isRaf = !!(opts && opts.isRaf);
  let attachedThisFrame = 0;
  let morePending = false;

  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    if (typeof n._zIndex !== 'number') n._zIndex = ++state._zCounter;
    else if (n._zIndex > state._zCounter) state._zCounter = n._zIndex;

    const isSel = !!(sel && sel.has(n));
    const isEditing = state.editingNodeId === n.id;
    const isVisible = !vpBox || isSel || isEditing || _boxIntersectsBBox(vpBox, n);

    let el = nodeEls.get(n.id);
    if (!isVisible) {
      if (el && el.parentNode) el.remove();
      continue;
    }

    if (!el || el.dataset.nodeType !== n.type) {
      if (el) el.remove();
      el = _createCanvasNodeEl(n);
      nodeEls.set(n.id, el);
    }
    if (!el.parentNode) {
      if (isRaf && attachedThisFrame >= _MAX_ATTACH_PER_FRAME) { morePending = true; continue; }
      canvasEl.appendChild(el);
      attachedThisFrame++;
    }

    const w = n.width || 250, h = n.height || 60;
    const isFocused = (singleSelected && isSel) || isEditing;
    const isPlaceholder = n.type !== 'group' && scale < CANVAS_CONFIG.zoomBreakpoint && !isEditing;
    const zVal = n.type === 'group' ? -Math.max(1, Math.round(w * h)) : (isFocused ? state._zCounter + 1 : n._zIndex);

    if (el._lastX !== n.x || el._lastY !== n.y) {
      el.style.transform = `translate(${n.x}px, ${n.y}px)`;
      el._lastX = n.x; el._lastY = n.y;
    }
    if (el._lastW !== w) {
      el.style.width = `${w}px`;
      el.style.setProperty('--canvas-node-width', `${w}px`);
      el._lastW = w;
    }
    if (el._lastH !== h) {
      el.style.height = `${h}px`;
      el.style.setProperty('--canvas-node-height', `${h}px`);
      el._lastH = h;
    }
    if (el._lastZ !== zVal) {
      el.style.zIndex = String(zVal);
      el._lastZ = zVal;
    }

    _applyCanvasColorClasses(el, n.color);
    const flags = (isSel ? 1 : 0) | (isFocused ? 2 : 0) | (isEditing ? 4 : 0) | (isPlaceholder ? 8 : 0);
    if (el._lastFlags !== flags) {
      el.classList.toggle('is-selected', isSel);
      el.classList.toggle('is-focused', isFocused);
      el.classList.toggle('is-editing', isEditing);
      el.classList.toggle('is-placeholder', isPlaceholder);
      el.setAttribute('aria-selected', isSel ? 'true' : 'false');
      el._lastFlags = flags;
    }

    if (typeof renderCanvasNodeContent === 'function') {
      renderCanvasNodeContent(state, n, el, isPlaceholder);
    }
  }

  if (morePending && typeof requestCanvasFrame === 'function') {
    requestCanvasFrame(state, { allNodes: true });
  }

  if (state.groupSelEl) {
    if (sel && sel.size > 1) {
      const box = _Camera.computeNodeBounds(Array.from(sel));
      if (box) {
        state.groupSelEl.classList.remove('hidden');
        state.groupSelEl.style.transform = `translate(${box.minX}px, ${box.minY}px)`;
        state.groupSelEl.style.width = `${box.width}px`;
        state.groupSelEl.style.height = `${box.height}px`;
      }
    } else {
      state.groupSelEl.classList.add('hidden');
    }
  }
}

function _syncCanvasInteractionLayer(state) {
  const layer = state && state.interactionLayerEl;
  if (!layer) return;
  if (state.readonly || state.editingNodeId) {
    layer.classList.add('hidden');
    delete layer.dataset.targetNodeId;
    return;
  }
  const sel = state._selection;
  let target = null;
  if (sel && sel.size === 1) {
    target = Array.from(sel)[0];
  } else if (state._hoverNodeId) {
    target = state._nodeById ? state._nodeById.get(state._hoverNodeId) : null;
  }
  if (!target) {
    layer.classList.add('hidden');
    delete layer.dataset.targetNodeId;
    return;
  }
  layer.classList.remove('hidden');
  layer.dataset.targetNodeId = target.id;
  layer.classList.toggle('is-selected', !!(sel && sel.has(target)));
  layer.style.transform = `translate(${target.x}px, ${target.y}px)`;
  layer.style.width = `${target.width || 250}px`;
  layer.style.height = `${target.height || 60}px`;
  layer.style.zIndex = String((state._zCounter || 1) + 2);
}
