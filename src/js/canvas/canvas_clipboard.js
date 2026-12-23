/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas/canvas_clipboard.js
   Copy/cut/paste (JSON + URL/markdown text) & drag-and-drop
   from the file tree, bottom dock, and external files.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _CANVAS_CLIP_STORAGE_KEY = 'jasper-canvas-clipboard';
let _canvasClipboardMem = null;

function _canvasBuildClipboardPayload(state) {
  if (!state || !state._selection || state._selection.size === 0) return null;
  const selIds = new Set(Array.from(state._selection).map(n => n.id));
  const nodes = Array.from(state._selection).map(n => {
    const copy = { ...n };
    delete copy._zIndex;
    delete copy._aspectRatio;
    return copy;
  });
  const edges = (state.model.edges || [])
    .filter(e => selIds.has(e.fromNode) && selIds.has(e.toNode))
    .map(e => ({ ...e }));
  return { kind: 'jasper-canvas-v1', nodes, edges };
}

function _canvasCopySelection(state) {
  const payload = _canvasBuildClipboardPayload(state);
  if (!payload) return false;
  _canvasClipboardMem = payload;
  const serialized = JSON.stringify(payload);
  try { localStorage.setItem(_CANVAS_CLIP_STORAGE_KEY, serialized); } catch (_e) { /* storage full */ }
  try {
    if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      Promise.resolve(navigator.clipboard.writeText(serialized)).catch(() => {});
    }
  } catch (_e) { /* clipboard denied */ }
  return true;
}

function _canvasCutSelection(leafId, state) {
  if (!state || state.readonly) return false;
  if (!_canvasCopySelection(state)) return false;
  if (typeof _canvasDeleteSelection === 'function') _canvasDeleteSelection(leafId, state);
  return true;
}

function _canvasReadClipboardMem() {
  if (_canvasClipboardMem && Array.isArray(_canvasClipboardMem.nodes) && _canvasClipboardMem.nodes.length) {
    return _canvasClipboardMem;
  }
  try {
    const raw = localStorage.getItem(_CANVAS_CLIP_STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      if (parsed && parsed.kind === 'jasper-canvas-v1' && Array.isArray(parsed.nodes) && parsed.nodes.length) {
        return parsed;
      }
    }
  } catch (_e) { /* ignore malformed */ }
  return null;
}

function _canvasPastePayloadAt(leafId, state, payload, targetWorld) {
  if (!state || state.readonly || !payload || !Array.isArray(payload.nodes) || !payload.nodes.length) return [];
  const bounds = _Camera.computeNodeBounds(payload.nodes);
  const anchor = targetWorld || _canvasDefaultPlacement(state);
  const dx = bounds ? Math.round(anchor.x - (bounds.minX + bounds.width / 2)) : 24;
  const dy = bounds ? Math.round(anchor.y - (bounds.minY + bounds.height / 2)) : 24;

  if (typeof _canvasSnapshot === 'function') _canvasSnapshot(state);
  const idMap = new Map();
  const created = [];
  for (const orig of payload.nodes) {
    const copy = { ...orig, id: _canvasMakeId('n'), x: Math.round(orig.x + dx), y: Math.round(orig.y + dy), _zIndex: ++state._zCounter };
    if (orig._extra) copy._extra = { ...orig._extra };
    idMap.set(orig.id, copy.id);
    state.model.nodes.push(copy);
    created.push(copy);
  }
  for (const e of payload.edges || []) {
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
  _canvasRevealScene(leafId, state);
  state._selection = new Set(created);
  state._selectedEdgeId = null;
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
  drawCanvasScene(state);
  return created;
}

// Pastes the last copied cards. Only for callers that have no clipboard text:
// the copied cards are kept across sessions, so they may be older than it.
function _canvasPaste(leafId, state, targetWorld) {
  if (!state || state.readonly) return false;
  const mem = _canvasReadClipboardMem();
  if (!mem) return false;
  _canvasPastePayloadAt(leafId, state, mem, targetWorld);
  return true;
}

function _canvasPasteText(leafId, state, text) {
  const trimmed = text.trim();
  if (!state || state.readonly || !trimmed) return;
  const safeUrl = typeof _canvasSafeHttpUrl === 'function' ? _canvasSafeHttpUrl(trimmed) : null;
  if (safeUrl) {
    const d = CANVAS_CONFIG.defaultLinkNode;
    _canvasAddNode(leafId, (_s, pos) => ({ id: _canvasMakeId('n'), type: 'link', x: Math.round(pos.x - d.width / 2), y: Math.round(pos.y - d.height / 2), width: d.width, height: d.height, url: safeUrl, color: null }));
  } else {
    const d = CANVAS_CONFIG.defaultTextNode;
    _canvasAddNode(leafId, (_s, pos) => ({ id: _canvasMakeId('n'), type: 'text', x: Math.round(pos.x - d.width / 2), y: Math.round(pos.y - d.height / 2), width: d.width, height: d.height, text: trimmed, color: null }));
  }
}

function _attachCanvasClipboardAndDrop(leafId, state, wrapper, signal) {
  window.addEventListener('copy', (ev) => {
    if (typeof _activeLeaf !== 'function' || _activeLeaf()?.id !== leafId) return;
    if (_canvasKeysBlocked() || _canvasTextSelectedOutside(wrapper)) return;
    const payload = _canvasBuildClipboardPayload(state);
    if (!payload) return;
    _canvasCopySelection(state);
    if (ev.clipboardData) {
      ev.preventDefault();
      ev.clipboardData.setData('text/plain', JSON.stringify(payload));
    }
  }, { signal });

  window.addEventListener('cut', (ev) => {
    if (state.readonly || typeof _activeLeaf !== 'function' || _activeLeaf()?.id !== leafId) return;
    if (_canvasKeysBlocked() || _canvasTextSelectedOutside(wrapper)) return;
    const payload = _canvasBuildClipboardPayload(state);
    if (!payload) return;
    if (ev.clipboardData) {
      ev.preventDefault();
      ev.clipboardData.setData('text/plain', JSON.stringify(payload));
    }
    _canvasCutSelection(leafId, state);
  }, { signal });

  window.addEventListener('paste', (ev) => {
    if (state.readonly || typeof _activeLeaf !== 'function' || _activeLeaf()?.id !== leafId) return;
    if (_canvasKeysBlocked()) return;
    const txt = ev.clipboardData ? ev.clipboardData.getData('text/plain') : '';
    if (txt) {
      try {
        const parsed = JSON.parse(txt);
        if (parsed && parsed.kind === 'jasper-canvas-v1' && Array.isArray(parsed.nodes)) {
          ev.preventDefault();
          _canvasPastePayloadAt(leafId, state, parsed);
          return;
        }
      } catch (_e) { /* treat as plain text/URL */ }
      ev.preventDefault();
      _canvasPasteText(leafId, state, txt);
      return;
    }
    if (_canvasPaste(leafId, state)) ev.preventDefault();
  }, { signal });

  wrapper.addEventListener('dragover', (ev) => {
    if (state.readonly) return;
    const types = ev.dataTransfer ? Array.from(ev.dataTransfer.types || []) : [];
    if (types.includes('application/x-jasper-file') || types.includes('application/x-jasper-canvas-tool') || types.includes('text/plain') || types.includes('Files')) {
      ev.preventDefault();
      wrapper.classList.add('is-drop-target');
    }
  }, { signal });

  wrapper.addEventListener('dragleave', () => {
    wrapper.classList.remove('is-drop-target');
  }, { signal });

  wrapper.addEventListener('drop', (ev) => {
    wrapper.classList.remove('is-drop-target');
    if (state.readonly || !ev.dataTransfer) return;
    const world = _Camera.worldFromScreen(state.view, wrapper, ev.clientX, ev.clientY);

    const tool = ev.dataTransfer.getData('application/x-jasper-canvas-tool');
    if (tool) {
      ev.preventDefault();
      if (tool === 'card') {
        const d = CANVAS_CONFIG.defaultTextNode;
        _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'text', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, text: '', color: null }));
      } else if (tool === 'group') {
        const d = CANVAS_CONFIG.defaultGroupNode;
        canvasAddGroup(leafId, { x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height });
      } else if (tool === 'note') canvasAddFromNote(leafId);
      else if (tool === 'media') canvasAddMedia(leafId);
      else if (tool === 'link') canvasAddLink(leafId);
      return;
    }

    const rawFile = ev.dataTransfer.getData('application/x-jasper-file');
    if (rawFile) {
      ev.preventDefault();
      try {
        const parsed = JSON.parse(rawFile);
        if (parsed && parsed.rel_path) {
          const d = CANVAS_CONFIG.defaultFileNode;
          _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'file', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, file: parsed.rel_path, subpath: null, color: null }));
        }
      } catch (_e) { /* ignore */ }
      return;
    }

    const txt = ev.dataTransfer.getData('text/plain');
    if (txt) {
      const safeUrl = typeof _canvasSafeHttpUrl === 'function' ? _canvasSafeHttpUrl(txt) : null;
      ev.preventDefault();
      if (safeUrl) {
        const d = CANVAS_CONFIG.defaultLinkNode;
        _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'link', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, url: safeUrl, color: null }));
      } else {
        const entry = typeof _canvasResolveVaultFile === 'function' ? _canvasResolveVaultFile(txt) : null;
        if (entry) {
          const d = CANVAS_CONFIG.defaultFileNode;
          _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'file', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, file: entry.rel_path, subpath: null, color: null }));
        } else {
          const d = CANVAS_CONFIG.defaultTextNode;
          _canvasAddNode(leafId, () => ({ id: _canvasMakeId('n'), type: 'text', x: Math.round(world.x - d.width / 2), y: Math.round(world.y - d.height / 2), width: d.width, height: d.height, text: txt, color: null }));
        }
      }
    }
  }, { signal });
}
