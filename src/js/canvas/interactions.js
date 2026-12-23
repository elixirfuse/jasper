/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/interactions.js
   DOM/SVG canvas interactions: pan, zoom, node/group drag,
   8-direction resize + snap, marquee, edge connect, dblclick.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _attachCanvasInteractions(leafId, state, redraw) {
  if (state.interactionCtl) state.interactionCtl.abort();
  const ctl = new AbortController();
  state.interactionCtl = ctl;
  const wrapper = state.wrapperEl;
  if (!wrapper) return;
  const signal = ctl.signal;

  let drag = null;
  let activePointerId = null;
  let didDrag = false;
  let prevEdgeClickId = null;

  function _nodeById(id) {
    if (!id) return null;
    if (state._nodeById && state._nodeById.has(id)) return state._nodeById.get(id);
    return ((state.model && state.model.nodes) || []).find(n => n.id === id) || null;
  }

  function _interactionTargetNode(el) {
    const layer = el && el.closest && el.closest('.canvas-node-interaction-layer');
    if (layer && layer.dataset.targetNodeId) return _nodeById(layer.dataset.targetNodeId);
    const nodeEl = el && el.closest && el.closest('.canvas-node');
    return nodeEl ? _nodeById(nodeEl.dataset.nodeId) : null;
  }

  function _viewportFilterNodes(nodes) {
    const box = typeof _canvasViewportWorldBBox === 'function' ? _canvasViewportWorldBBox(state, 200) : null;
    if (!box) return nodes;
    return nodes.filter(n => n.x <= box.maxX && n.x + (n.width || 250) >= box.minX && n.y <= box.maxY && n.y + (n.height || 60) >= box.minY);
  }

  function _incidentEdges(movedNodes) {
    if (!state._edgesByNode) return null;
    const set = new Set();
    for (const n of movedNodes) {
      const s = state._edgesByNode.get(n.id);
      if (s) { for (const e of s) set.add(e); }
    }
    return Array.from(set);
  }

  function _nodeAt(clientX, clientY, includeUnfocusedGroups) {
    const { x, y } = _Camera.worldFromScreen(state.view, wrapper, clientX, clientY);
    const nodes = (state.model && state.model.nodes) || [];
    const sel = state._selection;
    for (const wantGroup of [false, true]) {
      for (let i = nodes.length - 1; i >= 0; i--) {
        const n = nodes[i];
        if ((n.type === 'group') !== wantGroup) continue;
        if (wantGroup && !includeUnfocusedGroups && !(sel && sel.has(n))) continue;
        if (x >= n.x && x <= n.x + (n.width || 250) && y >= n.y && y <= n.y + (n.height || 60)) return n;
      }
    }
    return null;
  }

  function _hitNode(ev) {
    const el = ev.target && ev.target.closest && ev.target.closest('.canvas-node');
    if (el && wrapper.contains(el)) return _nodeById(el.dataset.nodeId);
    return _nodeAt(ev.clientX, ev.clientY, false);
  }

  function _collectDragNodes(baseList, includeGroupChildren) {
    const set = new Set(baseList);
    if (includeGroupChildren) {
      const all = (state.model && state.model.nodes) || [];
      for (const n of baseList) {
        if (n.type !== 'group') continue;
        for (const child of all) {
          if (child !== n && _canvasGroupContainsNode(n, child)) set.add(child);
        }
      }
    }
    return Array.from(set);
  }

  function _startMoveDrag(ev, primaryNode, selectionSet) {
    const pre = typeof _canvasCaptureSnapshot === 'function' ? _canvasCaptureSnapshot(state) : null;
    const moveNodes = _collectDragNodes(Array.from(selectionSet), !ev.altKey);
    const origPositions = new Map();
    for (const n of moveNodes) origPositions.set(n, { x: n.x, y: n.y });
    state._isDragging = true;
    drag = {
      kind: 'move', primary: primaryNode, origPositions,
      movedIds: moveNodes.map(n => n.id),
      incidentEdges: _incidentEdges(moveNodes),
      otherNodes: _viewportFilterNodes((state.model.nodes || []).filter(n => !origPositions.has(n))),
      startX: ev.clientX, startY: ev.clientY, pre,
    };
    didDrag = false;
    wrapper.classList.add('is-dragging');
    ev.preventDefault();
    redraw(state);
  }

  function _onDragStart(ev, pointerId) {
    if (drag) return;
    const t = ev.target;
    if (t && t.closest && t.closest('.canvas-controls, .canvas-card-menu, .canvas-menu-container, .canvas-text-editor, [contenteditable="true"], .canvas-link-open, .canvas-node-label')) {
      return;
    }
    if (typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(state);
    const capture = () => {
      activePointerId = pointerId;
      if (pointerId != null) { try { wrapper.setPointerCapture(pointerId); } catch (_) {} }
    };

    const ep = t && t.closest && t.closest('.canvas-edge-endpoint');
    if (ep && ev.button === 0 && !state.readonly) {
      const edge = (state.model.edges || []).find(e => e.id === ep.dataset.edgeId);
      const anchorNode = edge ? _nodeById(ep.dataset.end === 'from' ? edge.toNode : edge.fromNode) : null;
      if (edge && anchorNode) {
        drag = _canvasStartReconnectDrag(state, wrapper, edge, ep.dataset.end, anchorNode, ev);
        didDrag = false;
        capture();
        ev.preventDefault();
        ev.stopPropagation();
        return;
      }
    }

    const resizer = t && t.closest && t.closest('.canvas-node-resizer');
    if (resizer && ev.button === 0 && !state.readonly) {
      const node = _interactionTargetNode(resizer);
      if (node) {
        const pre = typeof _canvasCaptureSnapshot === 'function' ? _canvasCaptureSnapshot(state) : null;
        state._selection = new Set([node]);
        state._selectedEdgeId = null;
        state._isDragging = true;
        drag = {
          kind: 'resize', node, dir: resizer.dataset.resize,
          incidentEdges: _incidentEdges([node]),
          otherNodes: _viewportFilterNodes((state.model.nodes || []).filter(n => n !== node)),
          startX: ev.clientX, startY: ev.clientY,
          origX: node.x, origY: node.y, origW: node.width || 250, origH: node.height || 60, pre,
        };
        didDrag = false;
        capture();
        ev.preventDefault();
        ev.stopPropagation();
        redraw(state);
        return;
      }
    }

    const connPt = t && t.closest && t.closest('.canvas-node-connection-point');
    if (connPt && ev.button === 0 && !state.readonly) {
      const fromNode = _interactionTargetNode(connPt);
      if (fromNode) {
        drag = _canvasStartConnectDrag(state, wrapper, fromNode, connPt.dataset.side || 'right', ev);
        didDrag = false;
        capture();
        ev.preventDefault();
        ev.stopPropagation();
        return;
      }
    }

    if (t && t.closest && t.closest('.canvas-selection.mod-group-selection') && ev.button === 0 && !state.readonly && state._selection && state._selection.size > 1) {
      const primary = Array.from(state._selection)[0];
      _startMoveDrag(ev, primary, state._selection);
      capture();
      return;
    }

    const edgeG = t && t.closest && t.closest('.canvas-edges g[data-edge-id], .canvas-path-label-wrapper');
    if (edgeG && ev.button === 0 && !state._spaceDown) {
      const edgeId = edgeG.dataset.edgeId;
      state._selection = null;
      prevEdgeClickId = state._selectedEdgeId;
      state._selectedEdgeId = edgeId;
      ev.preventDefault();
      redraw(state);
      return;
    }

    const node = ev.button === 0 ? _hitNode(ev) : null;
    if (ev.button === 1 || ev.button === 2 || (ev.button === 0 && state._spaceDown)) {
      drag = { kind: 'pan', button: ev.button, startX: ev.clientX, startY: ev.clientY, origOffX: state.view.offsetX, origOffY: state.view.offsetY };
      didDrag = false;
      capture();
      if (ev.button !== 2) wrapper.classList.add('is-dragging');
      ev.preventDefault();
      return;
    }

    if (node && ev.button === 0) {
      state._selectedEdgeId = null;
      if (ev.shiftKey) {
        state._selection ||= new Set();
        if (state._selection.has(node)) state._selection.delete(node);
        else state._selection.add(node);
        if (state._selection.size === 0) state._selection = null;
        redraw(state);
        ev.preventDefault();
        return;
      }
      if (!(state._selection && state._selection.has(node))) state._selection = new Set([node]);
      if (node.type !== 'group') node._zIndex = ++state._zCounter;
      if (state.readonly) { redraw(state); return; }
      _startMoveDrag(ev, node, state._selection);
      capture();
      return;
    }

    if (ev.button === 0 && ev.shiftKey) {
      const startWorld = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
      state._selectedEdgeId = null;
      drag = { kind: 'marquee', startX: ev.clientX, startY: ev.clientY, startWorld };
      didDrag = false;
      capture();
      ev.preventDefault();
      return;
    }

    state._selection = null;
    state._selectedEdgeId = null;
    drag = { kind: 'pan', startX: ev.clientX, startY: ev.clientY, origOffX: state.view.offsetX, origOffY: state.view.offsetY };
    didDrag = false;
    capture();
    wrapper.classList.add('is-dragging');
    ev.preventDefault();
    redraw(state);
  }

  function _onDragMove(ev, pointerId) {
    if (!drag || activePointerId !== pointerId) return;
    const dx = ev.clientX - drag.startX;
    const dy = ev.clientY - drag.startY;
    if (Math.abs(dx) + Math.abs(dy) > 2) didDrag = true;
    // Still a click: snapping would move the card, and _onDragEnd saves drags only.
    if (!didDrag && (drag.kind === 'move' || drag.kind === 'resize')) return;
    const scale = state.view.scale || 1;

    if (drag.kind === 'pan') {
      if (drag.button === 2 && didDrag) wrapper.classList.add('is-dragging');
      state.view.offsetX = drag.origOffX + dx;
      state.view.offsetY = drag.origOffY + dy;
      if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { viewport: true, menu: true });
      else { _syncCanvasViewport(state); _syncCanvasSelectionMenu(leafId, state); }
      return;
    }

    if (drag.kind === 'move') {
      const pOrig = drag.origPositions.get(drag.primary);
      const candRect = { x: pOrig.x + dx / scale, y: pOrig.y + dy / scale, width: drag.primary.width || 250, height: drag.primary.height || 60 };
      let snapDx = 0, snapDy = 0, guides = [];
      if (!ev.altKey && !ev.metaKey) {
        const snap = _canvasSnapPosition(candRect, drag.otherNodes, {
          objectSnapDistance: CANVAS_CONFIG.objectSnapDistance, gridSpacing: CANVAS_CONFIG.gridSpacing, snapToGrid: state.snapToGrid,
        });
        snapDx = snap.dx; snapDy = snap.dy; guides = snap.guides;
      }
      for (const [n, orig] of drag.origPositions) {
        n.x = Math.round(orig.x + dx / scale + snapDx);
        n.y = Math.round(orig.y + dy / scale + snapDy);
      }
      _syncCanvasSnapGuides(state, guides);
      if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { nodes: drag.movedIds, edges: drag.incidentEdges });
      else { _syncCanvasNodes(state); _syncCanvasEdges(state, drag.incidentEdges); }
      return;
    }

    if (drag.kind === 'resize') {
      const minD = CANVAS_CONFIG.minContainerDimension;
      const dir = drag.dir;
      let x = drag.origX, y = drag.origY, w = drag.origW, h = drag.origH;
      const wdx = dx / scale, wdy = dy / scale;
      if (dir.includes('right')) w = Math.max(minD, drag.origW + wdx);
      if (dir.includes('bottom')) h = Math.max(minD, drag.origH + wdy);
      if (dir.includes('left')) { w = Math.max(minD, drag.origW - wdx); x = drag.origX + drag.origW - w; }
      if (dir.includes('top')) { h = Math.max(minD, drag.origH - wdy); y = drag.origY + drag.origH - h; }

      let guides = [];
      const ratio = drag.node._aspectRatio || 0;
      if (!ev.altKey && !ev.metaKey && ratio === 0) {
        const snap = _canvasSnapPosition({ x, y, width: w, height: h }, drag.otherNodes, {
          objectSnapDistance: CANVAS_CONFIG.objectSnapDistance, gridSpacing: CANVAS_CONFIG.gridSpacing, snapToGrid: state.snapToGrid,
          edgesX: dir.includes('right') ? ['end'] : (dir.includes('left') ? ['start'] : []),
          edgesY: dir.includes('bottom') ? ['end'] : (dir.includes('top') ? ['start'] : []),
        });
        if (dir.includes('right')) w = Math.max(minD, w + snap.dx);
        else if (dir.includes('left')) { const nw = Math.max(minD, w - snap.dx); x = drag.origX + drag.origW - nw; w = nw; }
        if (dir.includes('bottom')) h = Math.max(minD, h + snap.dy);
        else if (dir.includes('top')) { const nh = Math.max(minD, h - snap.dy); y = drag.origY + drag.origH - nh; h = nh; }
        guides = snap.guides;
      }
      if (ratio > 0 && !ev.shiftKey) {
        if (dir === 'top' || dir === 'bottom') w = Math.max(minD, h * ratio);
        else h = Math.max(minD, w / ratio);
        if (dir.includes('left')) x = drag.origX + drag.origW - w;
        if (dir.includes('top')) y = drag.origY + drag.origH - h;
      }
      drag.node.x = Math.round(x); drag.node.y = Math.round(y);
      drag.node.width = Math.round(w); drag.node.height = Math.round(h);
      _syncCanvasSnapGuides(state, guides);
      if (typeof requestCanvasFrame === 'function') requestCanvasFrame(state, { nodes: [drag.node.id], edges: drag.incidentEdges });
      else { _syncCanvasNodes(state); _syncCanvasEdges(state, drag.incidentEdges); }
      return;
    }

    if (drag.kind === 'connect' || drag.kind === 'reconnect') {
      _canvasMoveEdgeDrag(state, wrapper, drag, ev);
      return;
    }

    if (drag.kind === 'marquee' && state.marqueeEl) {
      const cur = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);
      const minX = Math.min(drag.startWorld.x, cur.x), minY = Math.min(drag.startWorld.y, cur.y);
      const width = Math.abs(cur.x - drag.startWorld.x), height = Math.abs(cur.y - drag.startWorld.y);
      state.marqueeEl.classList.remove('hidden');
      state.marqueeEl.style.transform = `translate(${minX}px, ${minY}px)`;
      state.marqueeEl.style.width = `${width}px`; state.marqueeEl.style.height = `${height}px`;
      const hits = (state.model.nodes || []).filter(n => _canvasRectsOverlap({ x: minX, y: minY, width, height }, n));
      state._selection = hits.length ? new Set(hits) : null;
      _syncCanvasNodes(state);
    }
  }

  let suppressContextMenu = false;
  function _onDragEnd(ev, pointerId, cancelled) {
    if (!drag) return;
    if (pointerId != null && activePointerId != null && pointerId !== activePointerId) return;
    const pid = activePointerId;
    activePointerId = null;
    if (pid != null) { try { wrapper.releasePointerCapture(pid); } catch (_) {} }
    wrapper.classList.remove('is-dragging');
    state._isDragging = false;
    _syncCanvasSnapGuides(state, []);
    if (!cancelled && drag.button === 2 && didDrag) suppressContextMenu = true;

    if (cancelled) {
      if (state.marqueeEl) state.marqueeEl.classList.add('hidden');
      state._draftEdge = null;
      // Keep what is on screen, and make it undoable and saved like a drop.
      if ((drag.kind === 'move' || drag.kind === 'resize') && didDrag && drag.pre) {
        if (typeof _canvasPushSnapshot === 'function') _canvasPushSnapshot(state, drag.pre);
        if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
      }
      drag = null;
      redraw(state);
      return;
    }
    if (drag.kind === 'marquee' && state.marqueeEl) {
      state.marqueeEl.classList.add('hidden');
    } else if (drag.kind === 'connect' || drag.kind === 'reconnect') {
      const curDrag = drag;
      drag = null;
      if (_canvasFinishEdgeDrag(leafId, state, curDrag, didDrag, ev, redraw)) return;
    } else if (didDrag && drag.pre) {
      if (typeof _canvasPushSnapshot === 'function') _canvasPushSnapshot(state, drag.pre);
      if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
    }
    drag = null;
    redraw(state);
  }

  wrapper.addEventListener('pointerdown', (ev) => {
    if (ev.pointerType === 'touch') return;
    _onDragStart(ev, ev.pointerId);
  }, { signal });
  window.addEventListener('pointermove', (ev) => _onDragMove(ev, ev.pointerId), { signal });
  window.addEventListener('pointerup', (ev) => _onDragEnd(ev, ev.pointerId, false), { signal });
  window.addEventListener('pointercancel', (ev) => _onDragEnd(ev, ev.pointerId, true), { signal });
  wrapper.addEventListener('lostpointercapture', (ev) => _onDragEnd(ev, ev.pointerId, true), { signal });
  window.addEventListener('blur', () => _onDragEnd(null, null, true), { signal });
  wrapper.addEventListener('mousedown', (ev) => _onDragStart(ev, null), { signal });
  window.addEventListener('mousemove', (ev) => { if (drag && activePointerId === null) _onDragMove(ev, null); }, { signal });
  window.addEventListener('mouseup', (ev) => { if (drag && activePointerId === null) _onDragEnd(ev, null, false); }, { signal });

  wrapper.addEventListener('contextmenu', (ev) => {
    ev.preventDefault();
    if (suppressContextMenu) { suppressContextMenu = false; return; }
    if (ev.target && ev.target.closest && ev.target.closest('.canvas-controls, .canvas-card-menu, .canvas-menu-container')) return;
    if (typeof _openCanvasContextMenu !== 'function') return;
    const edgeEl = ev.target && ev.target.closest && ev.target.closest('.canvas-edges g[data-edge-id], .canvas-path-label-wrapper');
    const hitEdgeId = edgeEl ? edgeEl.dataset.edgeId : null;
    const hitNode = hitEdgeId ? null : _hitNode(ev);
    _openCanvasContextMenu(leafId, state, ev, hitNode, hitEdgeId);
  }, { signal });

  wrapper.addEventListener('click', (ev) => {
    if (didDrag) { didDrag = false; return; }
    const edgeEl = ev.target && ev.target.closest && ev.target.closest('.canvas-edges g[data-edge-id], .canvas-path-label-wrapper');
    if (edgeEl && !state.readonly && edgeEl.dataset.edgeId === prevEdgeClickId) {
      state.editingEdgeId = edgeEl.dataset.edgeId;
      redraw(state);
    }
  }, { signal });

  if (typeof _attachCanvasKeyboard === 'function') _attachCanvasKeyboard(leafId, state, wrapper, redraw, signal);
  if (typeof _attachCanvasWheelAndTouch === 'function') _attachCanvasWheelAndTouch(state, wrapper, redraw, signal);
  if (typeof _attachCanvasClipboardAndDrop === 'function') _attachCanvasClipboardAndDrop(leafId, state, wrapper, signal);
  if (typeof _attachCanvasDblClickAndHover === 'function') {
    _attachCanvasDblClickAndHover(leafId, state, wrapper, redraw, {
      interactionTargetNode: _interactionTargetNode,
      hitNode: _hitNode,
      isDragging: () => !!drag,
    }, signal);
  }
}
