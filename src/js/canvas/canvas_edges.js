/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas_edges.js
   SVG edge rendering, arrowheads, selected endpoint handles,
   inline edge label editing, and snap guide lines.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _createEdgeEntry(edge) {
  const lineG = _svgEl('g', { 'data-edge-id': edge.id });
  const interactPath = _svgEl('path', null, 'canvas-interaction-path');
  const displayPath = _svgEl('path', null, 'canvas-display-path');
  lineG.appendChild(interactPath);
  lineG.appendChild(displayPath);

  const endG = _svgEl('g', { 'data-edge-id': edge.id });
  return {
    lineG,
    endG,
    interactPath,
    displayPath,
    fromArrow: null,
    toArrow: null,
    fromHandle: null,
    toHandle: null,
    labelEl: null,
  };
}

function _syncArrowEnd(entry, key, endG, anchor, side, enabled) {
  if (!enabled) {
    if (entry[key]) { entry[key].remove(); entry[key] = null; }
    return;
  }
  if (!entry[key]) {
    const g = _svgEl('g');
    g.appendChild(_svgEl('polygon', { points: CANVAS_ARROW_POINTS }, 'canvas-path-end'));
    endG.appendChild(g);
    entry[key] = g;
  }
  const rot = CANVAS_ARROW_ROTATION[side] || '0';
  entry[key].style.transform = `translate(${anchor.x}px, ${anchor.y}px) rotate(${rot}deg)`;
}

function _syncEdgeEndpointHandle(entry, key, endG, edgeId, endName, anchor, show) {
  if (!show) {
    if (entry[key]) { entry[key].remove(); entry[key] = null; }
    return;
  }
  if (!entry[key]) {
    const c = _svgEl('circle', {
      cx: anchor.x,
      cy: anchor.y,
      r: 6,
      'data-edge-id': edgeId,
      'data-end': endName,
    }, 'canvas-edge-endpoint');
    endG.appendChild(c);
    entry[key] = c;
    return;
  }
  entry[key].setAttribute('cx', String(anchor.x));
  entry[key].setAttribute('cy', String(anchor.y));
}

function _syncEdgeLabel(state, entry, edge, midpoint) {
  const isEditing = state.editingEdgeId === edge.id && !state.readonly;
  if (!edge.label && !isEditing) {
    if (entry.labelEl) { entry.labelEl.remove(); entry.labelEl = null; }
    return;
  }
  if (!entry.labelEl) {
    const wrap = document.createElement('div');
    wrap.className = 'canvas-path-label-wrapper';
    wrap.dataset.edgeId = edge.id;
    const textEl = document.createElement('div');
    textEl.className = 'canvas-path-label';
    wrap.appendChild(textEl);
    state.edgeLabelsEl.appendChild(wrap);
    entry.labelEl = wrap;
  }

  const wrap = entry.labelEl;
  const textEl = wrap.firstChild;
  wrap.style.left = `${midpoint.x}px`;
  wrap.style.top = `${midpoint.y}px`;
  _applyCanvasColorClasses(wrap, edge.color);
  wrap.classList.toggle('is-editing', isEditing);

  if (isEditing) {
    if (textEl.getAttribute('contenteditable') !== 'true') {
      textEl.textContent = edge.label || '';
      textEl.setAttribute('contenteditable', 'true');
      const commit = () => {
        if (textEl.getAttribute('contenteditable') !== 'true') return;
        if (typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(state);
        drawCanvasScene(state);
      };
      textEl.onpointerdown = ev => ev.stopPropagation();
      textEl.onkeydown = ev => {
        ev.stopPropagation();
        if (!ev.isComposing && (ev.key === 'Enter' || ev.key === 'Escape')) {
          ev.preventDefault();
          textEl.blur();
        }
      };
      textEl.onblur = commit;
      setTimeout(() => { if (textEl.isConnected) textEl.focus(); }, 0);
    }
  } else {
    textEl.setAttribute('contenteditable', 'false');
    textEl.textContent = edge.label || '';
  }
}

// A cubic stays inside the hull of its control points, so their box covers the
// whole line, also where both end cards are off screen.
function _canvasEdgeBounds(bez) {
  const pts = [bez.anchor1, bez.anchor2, bez.p1, bez.p2, bez.c1, bez.c2];
  const xs = pts.map(p => p.x), ys = pts.map(p => p.y);
  const x = Math.min(...xs), y = Math.min(...ys);
  return { x, y, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
}

function _syncCanvasEdges(state, subsetEdges) {
  if (!state.edgeLinesSvg || !state.edgeEndsSvg) return;
  const nodes = (state.model && state.model.nodes) || [];
  const byId = state._nodeById && state._nodeById.size === nodes.length ? state._nodeById : null;
  const fallbackMap = byId ? null : Object.create(null);
  if (fallbackMap) { for (const n of nodes) fallbackMap[n.id] = n; }

  const isPartial = Array.isArray(subsetEdges) && !state._draftEdge;
  const allEdges = (state.model && state.model.edges) || [];
  const list = isPartial ? subsetEdges : (state._draftEdge ? [...allEdges, state._draftEdge] : allEdges);

  if (!isPartial) {
    const liveIds = new Set(list.map(e => e.id));
    for (const [id, entry] of state._edgeEls) {
      if (!liveIds.has(id)) {
        entry.lineG.remove();
        entry.endG.remove();
        if (entry.labelEl) entry.labelEl.remove();
        state._edgeEls.delete(id);
      }
    }
  }

  const vpBox = nodes.length > _CULL_NODE_THRESHOLD ? _canvasViewportWorldBBox(state, 350) : null;
  for (const e of list) {
    const from = e._fromNodeObj || (byId ? byId.get(e.fromNode) : fallbackMap[e.fromNode]);
    const to = e._toNodeObj || (byId ? byId.get(e.toNode) : fallbackMap[e.toNode]);
    if (!from || !to) continue;

    let entry = state._edgeEls.get(e.id);
    const isSel = state._selectedEdgeId === e.id;
    const bez = _canvasEdgeBezier(from, to, e);
    if (vpBox && !isSel && e !== state._draftEdge && !_boxIntersectsBBox(vpBox, from) && !_boxIntersectsBBox(vpBox, to)
      && !_boxIntersectsBBox(vpBox, _canvasEdgeBounds(bez))) {
      if (entry) {
        if (entry.lineG.parentNode) entry.lineG.remove();
        if (entry.endG.parentNode) entry.endG.remove();
        if (entry.labelEl && entry.labelEl.parentNode) entry.labelEl.remove();
      }
      continue;
    }

    if (!entry) {
      entry = _createEdgeEntry(e);
      state._edgeEls.set(e.id, entry);
    }
    if (!entry.lineG.parentNode) state.edgeLinesSvg.appendChild(entry.lineG);
    if (!entry.endG.parentNode) state.edgeEndsSvg.appendChild(entry.endG);
    if (entry.labelEl && !entry.labelEl.parentNode) state.edgeLabelsEl.appendChild(entry.labelEl);

    entry.interactPath.setAttribute('d', bez.d);
    entry.displayPath.setAttribute('d', bez.d);
    _applyCanvasColorClasses(entry.lineG, e.color);
    _applyCanvasColorClasses(entry.endG, e.color);
    entry.lineG.classList.toggle('is-focused', isSel);
    entry.endG.classList.toggle('is-focused', isSel);

    _syncArrowEnd(entry, 'fromArrow', entry.endG, bez.anchor1, bez.fromSide, e.fromEnd === 'arrow');
    _syncArrowEnd(entry, 'toArrow', entry.endG, bez.anchor2, bez.toSide, e.toEnd === 'arrow');
    const showHandles = isSel && !state.readonly && e !== state._draftEdge;
    _syncEdgeEndpointHandle(entry, 'fromHandle', entry.endG, e.id, 'from', bez.anchor1, showHandles);
    _syncEdgeEndpointHandle(entry, 'toHandle', entry.endG, e.id, 'to', bez.anchor2, showHandles);
    _syncEdgeLabel(state, entry, e, bez.midpoint);
  }
}

function _syncCanvasSnapGuides(state, guides) {
  if (!state.snapsSvg) return;
  state.snapsSvg.textContent = '';
  for (const g of guides || []) {
    const line = g.axis === 'x'
      ? _svgEl('line', { x1: g.pos, y1: g.from, x2: g.pos, y2: g.to })
      : _svgEl('line', { x1: g.from, y1: g.pos, x2: g.to, y2: g.pos });
    state.snapsSvg.appendChild(line);
  }
}

function _canvasStartReconnectDrag(state, wrapper, edge, end, anchorNode, ev) {
  const pre = typeof _canvasCaptureSnapshot === 'function' ? _canvasCaptureSnapshot(state) : null;
  const pt = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
  const dummy = { id: '__draft_target__', x: pt.x, y: pt.y, width: 0, height: 0 };
  state._draftEdge = {
    ...edge,
    id: '__draft__',
    _fromNodeObj: end === 'from' ? dummy : anchorNode,
    _toNodeObj: end === 'from' ? anchorNode : dummy,
  };
  state._isDragging = true;
  _syncCanvasEdges(state);
  return { kind: 'reconnect', edge, end, anchorNode, dummy, targetSnap: null, startX: ev.clientX, startY: ev.clientY, pre };
}

function _canvasStartConnectDrag(state, wrapper, fromNode, side, ev) {
  const pre = typeof _canvasCaptureSnapshot === 'function' ? _canvasCaptureSnapshot(state) : null;
  const opposite = { top: 'bottom', bottom: 'top', left: 'right', right: 'left' }[side] || 'left';
  const pt = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
  const dummy = { id: '__draft_target__', x: pt.x, y: pt.y, width: 0, height: 0 };
  state._draftEdge = {
    id: '__draft__', fromNode: fromNode.id, _fromNodeObj: fromNode, fromSide: side, fromEnd: 'none',
    toNode: '__draft_target__', _toNodeObj: dummy, toSide: opposite, toEnd: 'arrow', color: null, label: null,
  };
  state._selection = null;
  state._selectedEdgeId = null;
  state._isDragging = true;
  _syncCanvasEdges(state);
  return { kind: 'connect', fromNode, fromSide: side, defaultToSide: opposite, dummy, targetSnap: null, startX: ev.clientX, startY: ev.clientY, pre };
}

function _canvasMoveEdgeDrag(state, wrapper, drag, ev) {
  const world = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
  const anchor = drag.kind === 'connect' ? drag.fromNode : drag.anchorNode;
  const snap = _canvasNearestConnectionSide(world, state.model.nodes, anchor, CANVAS_CONFIG.objectSnapDistance);
  drag.targetSnap = snap;
  if (drag.kind === 'connect') {
    if (snap) {
      state._draftEdge._toNodeObj = snap.node;
      state._draftEdge.toSide = snap.side;
    } else {
      drag.dummy.x = world.x; drag.dummy.y = world.y;
      state._draftEdge._toNodeObj = drag.dummy;
      state._draftEdge.toSide = drag.defaultToSide;
    }
  } else {
    const objKey = drag.end === 'from' ? '_fromNodeObj' : '_toNodeObj';
    const sideKey = drag.end === 'from' ? 'fromSide' : 'toSide';
    if (snap) {
      state._draftEdge[objKey] = snap.node;
      state._draftEdge[sideKey] = snap.side;
    } else {
      drag.dummy.x = world.x; drag.dummy.y = world.y;
      state._draftEdge[objKey] = drag.dummy;
    }
  }
  _syncCanvasEdges(state);
}

function _canvasFinishEdgeDrag(leafId, state, drag, didDrag, ev, redraw) {
  const snap = drag.targetSnap;
  state._draftEdge = null;
  if (drag.kind === 'connect') {
    if (snap && snap.node && snap.node !== drag.fromNode) {
      if (typeof _canvasPushSnapshot === 'function' && drag.pre) _canvasPushSnapshot(state, drag.pre);
      state.model.edges.push({
        id: _canvasMakeId('e'),
        fromNode: drag.fromNode.id, fromSide: drag.fromSide, fromEnd: 'none',
        toNode: snap.node.id, toSide: snap.side, toEnd: 'arrow', color: null, label: null,
      });
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
    } else if (didDrag && typeof _openCanvasEdgeDropMenu === 'function') {
      redraw(state);
      _openCanvasEdgeDropMenu(leafId, state, drag, ev.clientX, ev.clientY);
      return true;
    }
  } else if (snap && snap.node && snap.node !== drag.anchorNode) {
    if (typeof _canvasPushSnapshot === 'function' && drag.pre) _canvasPushSnapshot(state, drag.pre);
    if (drag.end === 'from') { drag.edge.fromNode = snap.node.id; drag.edge.fromSide = snap.side; }
    else { drag.edge.toNode = snap.node.id; drag.edge.toSide = snap.side; }
    if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  }
  return false;
}
