/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_persistence.js
   JSON Canvas 1.0 serialization and debounced write-back.
   ═══════════════════════════════════════════════════════ */

'use strict';

const canvasSaveTimers = new Map();
const CANVAS_SAVE_DELAY = 500;

// Tab ids whose file failed to read or parse (set by view_mounts.js). Their
// in-memory model is a placeholder, not the file's content, so writing it
// back would replace the original. Kept out of the tab object so the flag is
// never serialized into workspace.json.
const canvasLoadFailedTabs = new Set();

function _serializeCanvasNode(n) {
  const out = Object.assign({}, n._extra || {}, {
    id: n.id,
    type: n.type,
    x: Math.round(n.x || 0),
    y: Math.round(n.y || 0),
    width: Math.round(n.width || 250),
    height: Math.round(n.height || 60),
  });
  if (n.color) out.color = n.color;
  switch (n.type) {
    case 'text':
      out.text = typeof n.text === 'string' ? n.text : '';
      break;
    case 'file':
      out.file = typeof n.file === 'string' ? n.file : '';
      if (n.subpath) out.subpath = n.subpath;
      break;
    case 'link':
      out.url = typeof n.url === 'string' ? n.url : '';
      break;
    case 'group':
      if (n.label) out.label = n.label;
      if (n.background) {
        out.background = n.background;
        if (n.backgroundStyle && n.backgroundStyle !== 'cover') {
          out.backgroundStyle = n.backgroundStyle;
        }
      }
      break;
  }
  return out;
}

function _serializeCanvasEdge(e) {
  const out = Object.assign({}, e._extra || {}, {
    id: e.id,
    fromNode: e.fromNode,
  });
  if (e.fromSide) out.fromSide = e.fromSide;
  if (e.fromEnd && e.fromEnd !== 'none') out.fromEnd = e.fromEnd;
  out.toNode = e.toNode;
  if (e.toSide) out.toSide = e.toSide;
  if (e.toEnd && e.toEnd !== 'arrow') out.toEnd = e.toEnd;
  if (e.color) out.color = e.color;
  if (e.label) out.label = e.label;
  return out;
}

// Serialize {nodes, edges} back to Obsidian-compatible JSON Canvas text,
// ordering groups largest-first followed by cards in z-order, omitting default/
// empty optional fields, and preserving unknown root/node/edge properties.
function serializeCanvasModel(canvasState) {
  const model = (canvasState && canvasState.model) || { nodes: [], edges: [] };
  const rawNodes = Array.isArray(model.nodes) ? model.nodes : [];
  const indexed = rawNodes.map((n, idx) => ({ n, idx }));
  indexed.sort((a, b) => {
    const ag = a.n.type === 'group';
    const bg = b.n.type === 'group';
    if (ag && bg) {
      const areaA = (a.n.width || 0) * (a.n.height || 0);
      const areaB = (b.n.width || 0) * (b.n.height || 0);
      return areaB !== areaA ? areaB - areaA : a.idx - b.idx;
    }
    if (ag !== bg) return ag ? -1 : 1;
    const za = typeof a.n._zIndex === 'number' ? a.n._zIndex : a.idx;
    const zb = typeof b.n._zIndex === 'number' ? b.n._zIndex : b.idx;
    return za !== zb ? za - zb : a.idx - b.idx;
  });

  const payload = Object.assign({}, model._extra || {}, {
    nodes: indexed.map(item => _serializeCanvasNode(item.n)),
    edges: (Array.isArray(model.edges) ? model.edges : []).map(_serializeCanvasEdge),
  });
  return JSON.stringify(payload, null, '\t');
}

// The tab owning the leaf's canvas model (see _canvasActiveTabId in canvas.js).
function _canvasOwnerTabId(leafId, leaf) {
  const cs = typeof CANVAS_STATE !== 'undefined' ? CANVAS_STATE.get(leafId) : null;
  return (cs && cs.tabId) || (leaf ? leaf.activeTabId : null);
}

// Vault path of the canvas a pane shows: its text cards' relative links start
// there.
function _canvasPath(leafId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const ownerId = _canvasOwnerTabId(leafId, leaf);
  return leaf?.tabs?.find(t => t.id === ownerId)?.path || null;
}

function scheduleCanvasSave(leafId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const ownerId = _canvasOwnerTabId(leafId, leaf);
  const tab = leaf ? leaf.tabs.find(t => t.id === ownerId) : null;
  if (!tab || tab.path == null) return; // only vault-backed canvas files persist
  if (canvasLoadFailedTabs.has(tab.id)) return; // never overwrite an unreadable file
  tab._version = (tab._version || 0) + 1;
  if (!tab.dirty) {
    tab._diskText = tab.content;
    tab.dirty = true;
    renderTabs(leafId);
  }
  clearTimeout(canvasSaveTimers.get(leafId));
  canvasSaveTimers.set(leafId, setTimeout(() => saveActiveCanvasTab(tab.id, leafId), CANVAS_SAVE_DELAY));
}

async function saveActiveCanvasTab(tabId, leafId) {
  const leaf = leafId ? findNodeById(state.workspace.root, leafId) : null;
  const tab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!tab || tab.path == null || !tab.dirty) return;
  if (canvasLoadFailedTabs.has(tab.id)) return;
  if (state.vaultSwitching) return; // see _prepareVaultSwitch (file_tree.js)
  if (tab._renaming) return; // its path is about to change (see saveActiveTab)
  // The leaf's state may hold ANOTHER canvas's model (or none): writing that
  // would put its content into this tab's file. The tab's own text is then
  // the newest copy, kept up to date below and in _keepLiveCanvasText.
  const live = CANVAS_STATE.get(leafId);
  const canvasState = live && (!live.tabId || live.tabId === tab.id) ? live : null;
  if (!canvasState && tab.content == null) return;
  const snapshot = canvasState ? serializeCanvasModel(canvasState) : tab.content;
  // Before the write, not after: every mount parses tab.content, so a tab
  // that kept the text it was opened with showed the old canvas again, and
  // the next edit saved that over the file.
  tab.content = snapshot;
  if (tab._conflict) return; // see external_conflict.js
  try {
    await api.writeFile(tab.path, snapshot, tab);
    if (typeof _syncSiblingTabs === 'function') _syncSiblingTabs(tab, snapshot);
    if ((canvasState ? serializeCanvasModel(canvasState) : tab.content) === snapshot) {
      tab._version = (tab._version || 0) + 1;
      tab.dirty = false;
      renderTabs(leaf.id);
    }
  } catch (err) {
    if (err.code === 'Changed') { await noteExternalChange(tab.path, [tab]); return; }
    showToast(I18n.t('toast.canvas_save_failed', { reason: err.message || err.code }));
  }
}

// The same tab is about to be mounted again (a pane split rebuilds every
// leaf) while its save is still pending: carry the live model over, because
// the mount replaces it with whatever tab.content parses to.
function _keepLiveCanvasText(leafId, tab) {
  const cs = CANVAS_STATE.get(leafId);
  if (!cs || cs.tabId !== tab.id) return;
  if (typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(cs);
  if (tab.dirty && !canvasLoadFailedTabs.has(tab.id)) tab.content = serializeCanvasModel(cs);
}

function flushCanvasSave(leafId) {
  const cs = typeof _canvasStateFor === 'function' ? _canvasStateFor(leafId) : null;
  if (cs && typeof _canvasCommitActiveEdit === 'function') _canvasCommitActiveEdit(cs);
  const t = canvasSaveTimers.get(leafId);
  if (!t) return;
  clearTimeout(t);
  canvasSaveTimers.delete(leafId);
  const leaf = findNodeById(state.workspace.root, leafId);
  const ownerId = _canvasOwnerTabId(leafId, leaf);
  if (leaf && ownerId) saveActiveCanvasTab(ownerId, leafId);
}

function flushAllCanvasSavesNow() {
  canvasSaveTimers.forEach(t => clearTimeout(t));
  canvasSaveTimers.clear();
  if (typeof CANVAS_STATE !== 'undefined' && typeof _canvasCommitActiveEdit === 'function') {
    for (const cs of CANVAS_STATE.values()) _canvasCommitActiveEdit(cs);
  }
  if (!window.__TAURI__) return Promise.resolve();
  const saves = [];
  const walk = (node) => {
    if (!node) return;
    if (node.tabs) {
      for (const tab of node.tabs) {
        if (tab.type === 'canvas' && tab.dirty) saves.push(saveActiveCanvasTab(tab.id, node.id));
      }
    }
    if (node.children) node.children.forEach(walk);
  };
  walk(state.workspace && state.workspace.root);
  return Promise.all(saves);
}

const canvasVpTimers = new Map();

function _canvasViewportKey(filePath) {
  return filePath ? `jasper-canvas-vp:${filePath}` : null;
}

function _canvasLoadViewport(filePath) {
  const key = _canvasViewportKey(filePath);
  if (!key) return null;
  try {
    const raw = localStorage.getItem(key);
    if (!raw) return null;
    const v = JSON.parse(raw);
    if (v && Number.isFinite(v.offsetX) && Number.isFinite(v.offsetY) && Number.isFinite(v.scale) && v.scale > 0) {
      return { offsetX: v.offsetX, offsetY: v.offsetY, scale: v.scale };
    }
  } catch (_e) { /* ignore corrupt storage */ }
  return null;
}

function _canvasSaveViewport(canvasState) {
  const key = canvasState && _canvasViewportKey(canvasState.filePath);
  if (!key) return;
  clearTimeout(canvasVpTimers.get(canvasState.leafId));
  canvasVpTimers.set(canvasState.leafId, setTimeout(() => {
    try {
      localStorage.setItem(key, JSON.stringify({
        offsetX: Math.round(canvasState.view.offsetX || 0),
        offsetY: Math.round(canvasState.view.offsetY || 0),
        scale: Number((canvasState.view.scale || 1).toFixed(4)),
      }));
    } catch (_e) { /* storage full */ }
  }, 250));
}

function refreshCanvasFileEmbeds(relPath) {
  if (!relPath || typeof CANVAS_STATE === 'undefined') return;
  const low = String(relPath).toLowerCase();
  const base = low.split('/').pop();
  for (const cs of CANVAS_STATE.values()) {
    let dirty = false;
    for (const n of (cs.model && cs.model.nodes) || []) {
      const target = n.type === 'file' ? n.file : (n.type === 'group' ? n.background : null);
      if (!target) continue;
      const tLow = String(target).toLowerCase();
      if (tLow === low || tLow === base) {
        const el = cs._nodeEls && cs._nodeEls.get(n.id);
        const contentEl = el && el.querySelector(':scope > .canvas-node-container > .canvas-node-content');
        if (contentEl) delete contentEl.dataset.contentKey;
        dirty = true;
      }
    }
    if (dirty && typeof requestCanvasFrame === 'function') requestCanvasFrame(cs, { allNodes: true });
  }
}
