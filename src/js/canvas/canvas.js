/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas.js
   .canvas (JSON Canvas) per-leaf mount, draw orchestrator,
   node/edge mutations, and HD PNG export.
   ═══════════════════════════════════════════════════════ */

'use strict';

const CANVAS_STATE = new Map();

// The tab a leaf's canvas state belongs to. A leaf has ONE state but can hold
// several canvas tabs; saves must target the tab whose model is in the state,
// never whatever tab is active by the time a debounce fires.
function _canvasActiveTabId(leafId) {
  if (typeof findNodeById !== 'function' || typeof state === 'undefined' || !state.workspace) return null;
  const leaf = findNodeById(state.workspace.root, leafId);
  return leaf ? leaf.activeTabId || null : null;
}

function _ensureCanvasState(leafId) {
  let s = CANVAS_STATE.get(leafId);
  if (!s) {
    s = {
      leafId,
      tabId: _canvasActiveTabId(leafId),
      model: { nodes: [], edges: [] },
      view: { offsetX: 0, offsetY: 0, scale: 1 },
      wrapperEl: null,
      canvas: null,
      container: null,
      interactionCtl: null,
      resizeObs: null,
      _selection: null,
      _selectedEdgeId: null,
      editingNodeId: null,
      editingEdgeId: null,
      readonly: false,
      snapToGrid: false,
      _zCounter: 0,
      _nodeEls: new Map(),
      _edgeEls: new Map(),
      _nodeById: new Map(),
      _edgesByNode: new Map(),
      _dirtyNodes: new Set(),
      _dirtyEdges: new Set(),
      _viewportDirty: false,
      _menuDirty: false,
      _rafId: 0,
      _animRaf: 0,
      filePath: null,
      _hoverNodeId: null,
      _lastMenuKey: '',
      _domReady: false,
      _isDragging: false,
      _spaceDown: false,
      _draftEdge: null,
    };
    CANVAS_STATE.set(leafId, s);
  }
  return s;
}

function _canvasStateFor(leafId) {
  return CANVAS_STATE.get(leafId) || null;
}

// The counter keeps ids made in the same millisecond apart (a duplicate of
// hundreds of cards): the parser drops a second node with an id it has seen.
let _canvasIdSeq = 0;
function _canvasMakeId(prefix) {
  return prefix + Date.now().toString(36) + Math.random().toString(36).slice(2, 6) + '_' + (_canvasIdSeq++).toString(36);
}

function _rebuildCanvasIndexes(state) {
  if (!state || !state.model) return;
  const byId = state._nodeById || (state._nodeById = new Map());
  const byEdge = state._edgesByNode || (state._edgesByNode = new Map());
  byId.clear();
  byEdge.clear();
  for (const n of state.model.nodes || []) byId.set(n.id, n);
  for (const e of state.model.edges || []) {
    let s1 = byEdge.get(e.fromNode);
    if (!s1) { s1 = new Set(); byEdge.set(e.fromNode, s1); }
    s1.add(e);
    let s2 = byEdge.get(e.toNode);
    if (!s2) { s2 = new Set(); byEdge.set(e.toNode, s2); }
    s2.add(e);
  }
}

function requestCanvasFrame(state, opts) {
  if (!state || !state.wrapperEl) return;
  const o = opts || {};
  if (o.viewport) state._viewportDirty = true;
  if (o.allNodes) state._dirtyNodes.add('__all__');
  else if (o.nodes) { for (const id of o.nodes) state._dirtyNodes.add(id); }
  if (o.allEdges) state._dirtyEdges.add('__all__');
  else if (o.edges) { for (const e of o.edges) state._dirtyEdges.add(e); }
  if (o.menu) state._menuDirty = true;

  if (state._rafId) return;
  const sched = typeof requestAnimationFrame === 'function' ? requestAnimationFrame : (fn => setTimeout(fn, 16));
  state._rafId = sched(() => {
    state._rafId = 0;
    if (!state.wrapperEl || !CANVAS_STATE.has(state.leafId)) return;
    _ensureCanvasDom(state);
    const vpDirty = state._viewportDirty;
    const nodesDirty = state._dirtyNodes.size > 0;
    const allEdges = state._dirtyEdges.has('__all__');
    const edgeSubset = (!allEdges && state._dirtyEdges.size > 0) ? Array.from(state._dirtyEdges) : null;
    const edgesDirty = state._dirtyEdges.size > 0;
    const menuDirty = state._menuDirty || vpDirty;

    state._viewportDirty = false;
    state._dirtyNodes.clear();
    state._dirtyEdges.clear();
    state._menuDirty = false;

    if (vpDirty) {
      _syncCanvasViewport(state);
      if (typeof _canvasSaveViewport === 'function') _canvasSaveViewport(state);
    }
    // Cards and edges are both culled by the number of cards, so both follow a pan.
    const culls = (state.model.nodes || []).length > _CULL_NODE_THRESHOLD;
    if (nodesDirty || (vpDirty && culls)) _syncCanvasNodes(state, { isRaf: true });
    if (edgesDirty || (vpDirty && culls)) _syncCanvasEdges(state, vpDirty ? null : edgeSubset);
    if (typeof _syncCanvasInteractionLayer === 'function') _syncCanvasInteractionLayer(state);
    if (menuDirty && typeof _syncCanvasSelectionMenu === 'function') _syncCanvasSelectionMenu(state.leafId, state);
  });
}

function mountCanvasScene(leafId, sceneEl, containerEl, model, opts) {
  const state = _ensureCanvasState(leafId);
  state.leafId = leafId;
  const tabId = (opts && opts.tabId) || state.tabId || _canvasActiveTabId(leafId);
  if (state.tabId && tabId !== state.tabId) {
    // Another canvas file: its undo history must not replay into this one.
    state._undoStack = [];
    state._redoStack = [];
  }
  state.tabId = tabId;
  state.filePath = (opts && opts.filePath) || state.filePath || null;
  state.wrapperEl = sceneEl || null;
  state.canvas = state.wrapperEl;
  state.container = containerEl || null;
  state.model = model && typeof model === 'object'
    ? {
      nodes: Array.isArray(model.nodes) ? model.nodes : [],
      edges: Array.isArray(model.edges) ? model.edges : [],
      ...(model._extra ? { _extra: model._extra } : {}),
    }
    : { nodes: [], edges: [] };
  state._selection = null;
  state._selectedEdgeId = null;
  state.editingNodeId = null;
  state.editingEdgeId = null;
  state._hoverNodeId = null;
  state._lastMenuKey = '';
  state._domReady = false;
  state._zCounter = state.model.nodes.length;
  _rebuildCanvasIndexes(state);

  if (!state.wrapperEl) return;

  _ensureCanvasDom(state);
  _attachCanvasInteractions(leafId, state, drawCanvasScene);

  const savedVp = typeof _canvasLoadViewport === 'function' ? _canvasLoadViewport(state.filePath) : null;
  if (savedVp) {
    Object.assign(state.view, savedVp);
  } else if (opts && opts.fitView && state.model.nodes.length > 0 && state.container && state.container.clientWidth > 0 && state.container.clientHeight > 0) {
    const bounds = _Camera.computeNodeBounds(state.model.nodes);
    if (bounds) {
      _Camera.zoomToFit(state.view, state.wrapperEl, bounds, 48, {
        minScale: CANVAS_CONFIG.minScale,
        maxScale: CANVAS_CONFIG.maxScale,
      });
    }
  }

  drawCanvasScene(state);

  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  if (state.container && typeof ResizeObserver !== 'undefined') {
    let lastW = state.container.clientWidth, lastH = state.container.clientHeight;
    state.resizeObs = new ResizeObserver(() => {
      const c = state.container;
      if (!c) return;
      const w = c.clientWidth, h = c.clientHeight;
      if (!w || !h || (w === lastW && h === lastH)) return;
      lastW = w; lastH = h;
      drawCanvasScene(state);
    });
    state.resizeObs.observe(state.container);
  }
}

// `keepBase`: the leaf goes on showing a base, whose plugin view may stay.
function disposeCanvasLeaf(leafId, keepBase) {
  if (!keepBase) window._disposeBasesHost?.(leafId);
  const state = CANVAS_STATE.get(leafId);
  if (!state) return;
  // Commit an in-progress edit AND write any pending debounced save now: the
  // timer would otherwise fire after CANVAS_STATE is gone and drop the edits.
  if (typeof flushCanvasSave === 'function') flushCanvasSave(leafId);
  else if (typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(state);
  const cancel = typeof cancelAnimationFrame === 'function' ? cancelAnimationFrame : clearTimeout;
  if (state._rafId) { cancel(state._rafId); state._rafId = 0; }
  if (state._animRaf && typeof cancelAnimationFrame === 'function') { cancelAnimationFrame(state._animRaf); state._animRaf = 0; }
  if (state.interactionCtl) { state.interactionCtl.abort(); state.interactionCtl = null; }
  if (state.resizeObs) { state.resizeObs.disconnect(); state.resizeObs = null; }
  if (state.wrapperEl) {
    if (typeof _cleanupMermaidDiagrams === 'function') _cleanupMermaidDiagrams(state.wrapperEl);
    state.wrapperEl.textContent = '';
  }
  if (state._nodeEls) state._nodeEls.clear();
  if (state._edgeEls) state._edgeEls.clear();
  CANVAS_STATE.delete(leafId);
}

function drawCanvasScene(state) {
  if (!state || !state.wrapperEl) return;
  _rebuildCanvasIndexes(state);
  _ensureCanvasDom(state);
  _syncCanvasViewport(state);
  _syncCanvasNodes(state);
  _syncCanvasEdges(state);
  if (typeof _syncCanvasInteractionLayer === 'function') _syncCanvasInteractionLayer(state);
  if (typeof _syncCanvasSelectionMenu === 'function') _syncCanvasSelectionMenu(state.leafId, state);
  if (typeof _updateCanvasControlsUI === 'function') _updateCanvasControlsUI(state);
  if (typeof _canvasSaveViewport === 'function') _canvasSaveViewport(state);
}

function _canvasDefaultPlacement(state) {
  const scale = state.view.scale || 1;
  const w = (state.wrapperEl && state.wrapperEl.clientWidth) || 800;
  const h = (state.wrapperEl && state.wrapperEl.clientHeight) || 600;
  return { x: (w / 2 - state.view.offsetX) / scale, y: (h / 2 - state.view.offsetY) / scale };
}

function _canvasRevealScene(leafId, state) {
  const sceneEl = _leafEl(leafId, 'canvas-scene');
  const emptyEl = _leafEl(leafId, 'canvas-empty');
  const container = _leafEl(leafId, 'view-canvas');
  emptyEl?.classList.add('hidden');
  sceneEl?.classList.remove('hidden');
  // A rebuilt workspace has a new scene element, and an empty board is not
  // mounted by _loadCanvasTab: the state then still points at the old one.
  // tabId and filePath stay as they are in the state.
  if (sceneEl && state.wrapperEl !== sceneEl) mountCanvasScene(leafId, sceneEl, container, state.model);
}

function _canvasAddNode(leafId, createNode) {
  const state = _ensureCanvasState(leafId);
  if (state.readonly) return null;
  const pos = _canvasDefaultPlacement(state);
  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
  const node = createNode(state, pos);
  node._zIndex = ++state._zCounter;
  state.model.nodes.push(node);
  state._selection = new Set([node]);
  state._selectedEdgeId = null;
  _canvasRevealScene(leafId, state);
  drawCanvasScene(state);
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  return node;
}

function canvasAddBlankCard(leafId) {
  const d = CANVAS_CONFIG.defaultTextNode;
  return _canvasAddNode(leafId, (_s, pos) => ({
    id: _canvasMakeId('n'),
    type: 'text',
    x: Math.round(pos.x - d.width / 2),
    y: Math.round(pos.y - d.height / 2),
    width: d.width,
    height: d.height,
    text: '',
    color: null,
  }));
}

function _canvasAddFileNode(leafId, file) {
  if (!file || !file.rel_path) return null;
  const d = CANVAS_CONFIG.defaultFileNode;
  return _canvasAddNode(leafId, (_s, pos) => ({
    id: _canvasMakeId('n'),
    type: 'file',
    x: Math.round(pos.x - d.width / 2),
    y: Math.round(pos.y - d.height / 2),
    width: d.width,
    height: d.height,
    file: file.rel_path,
    subpath: null,
    color: null,
  }));
}

function canvasAddFromNote(leafId) {
  if (typeof openQuickSwitcher !== 'function') return;
  openQuickSwitcher({
    filter: (f) => f.name.toLowerCase().endsWith('.md'),
    onPick: (f) => _canvasAddFileNode(leafId, f),
  });
}

const CANVAS_MEDIA_EXTENSIONS = [
  '.png', '.jpg', '.jpeg', '.gif', '.svg', '.webp', '.bmp', '.avif',
  '.mp4', '.mov', '.webm', '.mp3', '.wav', '.ogg', '.m4a', '.flac', '.pdf',
];

function canvasAddMedia(leafId) {
  if (typeof openQuickSwitcher !== 'function') return;
  openQuickSwitcher({
    filter: (f) => CANVAS_MEDIA_EXTENSIONS.some(ext => f.name.toLowerCase().endsWith(ext)),
    onPick: (f) => _canvasAddFileNode(leafId, f),
  });
}

function canvasAddLink(leafId, url) {
  const state = _ensureCanvasState(leafId);
  if (state.readonly) return;
  const commitUrl = (raw) => {
    const safe = typeof _canvasSafeHttpUrl === 'function' ? _canvasSafeHttpUrl(raw) : null;
    if (!safe) {
      if (typeof showToast === 'function') showToast(_ct('canvas.invalid_url', 'Enter a valid http:// or https:// URL'));
      return;
    }
    const d = CANVAS_CONFIG.defaultLinkNode;
    _canvasAddNode(leafId, (_s, pos) => ({
      id: _canvasMakeId('n'),
      type: 'link',
      x: Math.round(pos.x - d.width / 2),
      y: Math.round(pos.y - d.height / 2),
      width: d.width,
      height: d.height,
      url: safe,
      color: null,
    }));
  };
  if (typeof url === 'string') { commitUrl(url); return; }
  _canvasRevealScene(leafId, state);
  if (typeof _openCanvasInlinePrompt === 'function') {
    const pos = _canvasDefaultPlacement(state);
    const scale = state.view.scale || 1;
    if (state.menuContainerEl) {
      state.menuContainerEl.style.left = `${pos.x * scale + state.view.offsetX}px`;
      state.menuContainerEl.style.top = `${Math.max(48, pos.y * scale + state.view.offsetY)}px`;
    }
    _openCanvasInlinePrompt(state, 'https://example.com', '', commitUrl);
  }
}

function canvasAddGroup(leafId, rect) {
  const state = _ensureCanvasState(leafId);
  if (state.readonly) return null;
  const sel = state._selection && state._selection.size ? Array.from(state._selection) : null;
  let box = rect;
  if (!box && sel) {
    const b = _Camera.computeNodeBounds(sel);
    if (b) box = { x: Math.round(b.minX - 24), y: Math.round(b.minY - 36), width: Math.round(b.width + 48), height: Math.round(b.height + 60) };
  }
  const d = CANVAS_CONFIG.defaultGroupNode;
  return _canvasAddNode(leafId, (_s, pos) => ({
    id: _canvasMakeId('n'),
    type: 'group',
    x: box ? box.x : Math.round(pos.x - d.width / 2),
    y: box ? box.y : Math.round(pos.y - d.height / 2),
    width: box ? box.width : d.width,
    height: box ? box.height : d.height,
    label: _ct('canvas.group_default', 'Group'),
    background: null,
    backgroundStyle: null,
    color: null,
  }));
}

function _canvasDeleteSelection(leafId, state) {
  if (state.readonly) return;
  const sel = state._selection;
  const edgeId = state._selectedEdgeId;
  if ((!sel || sel.size === 0) && !edgeId) return;
  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
  if (sel && sel.size > 0) {
    const removedIds = new Set(Array.from(sel).map(n => n.id));
    state.model.nodes = state.model.nodes.filter(n => !removedIds.has(n.id));
    state.model.edges = state.model.edges.filter(e => !removedIds.has(e.fromNode) && !removedIds.has(e.toNode));
    state._selection = null;
  } else if (edgeId) {
    state.model.edges = state.model.edges.filter(e => e.id !== edgeId);
    state._selectedEdgeId = null;
  }
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  drawCanvasScene(state);
}

function _canvasDuplicateSelection(leafId, state) {
  if (state.readonly || !state._selection || state._selection.size === 0) return;
  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
  const idMap = new Map();
  const clones = [];
  for (const orig of state._selection) {
    const copy = { ...orig, id: _canvasMakeId('n'), x: Math.round(orig.x + 24), y: Math.round(orig.y + 24), _zIndex: ++state._zCounter };
    if (orig._extra) copy._extra = { ...orig._extra };
    idMap.set(orig.id, copy.id);
    state.model.nodes.push(copy);
    clones.push(copy);
  }
  for (const e of state.model.edges.slice()) {
    if (idMap.has(e.fromNode) && idMap.has(e.toNode)) {
      state.model.edges.push({
        ...e,
        id: _canvasMakeId('e'),
        fromNode: idMap.get(e.fromNode),
        toNode: idMap.get(e.toNode),
        ...(e._extra ? { _extra: { ...e._extra } } : {}),
      });
    }
  }
  state._selection = new Set(clones);
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  drawCanvasScene(state);
}
