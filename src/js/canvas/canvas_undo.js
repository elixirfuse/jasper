/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_undo.js
   Undo and redo logic for canvas scene mutations.
   ═══════════════════════════════════════════════════════ */

'use strict';

const MAX_UNDO_DEPTH = 50;

function _cloneCanvasEntry(entry) {
  const copy = { ...entry };
  if (entry._extra && typeof entry._extra === 'object') {
    copy._extra = { ...entry._extra };
  }
  return copy;
}

function _canvasCaptureSnapshot(state) {
  const nodes = (state.model.nodes || []).map(_cloneCanvasEntry);
  const edges = (state.model.edges || []).map(_cloneCanvasEntry);
  const snap = { nodes, edges };
  if (state.model._extra && typeof state.model._extra === 'object') {
    snap._extra = { ...state.model._extra };
  }
  return snap;
}

function _canvasPushSnapshot(state, snapshot) {
  state._undoStack ||= [];
  state._redoStack ||= [];
  state._undoStack.push(snapshot);
  while (state._undoStack.length > MAX_UNDO_DEPTH) state._undoStack.shift();
  state._redoStack.length = 0;
  if (typeof _updateCanvasControlsUI === 'function') _updateCanvasControlsUI(state);
}

function _canvasSnapshot(state) {
  _canvasPushSnapshot(state, _canvasCaptureSnapshot(state));
}

function _canvasUndo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state || state.readonly) return;
  if (!state._undoStack || state._undoStack.length === 0) return;
  _canvasSwapStack(state, '_undoStack', '_redoStack');
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
}

function _canvasRedo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state || state.readonly) return;
  if (!state._redoStack || state._redoStack.length === 0) return;
  _canvasSwapStack(state, '_redoStack', '_undoStack');
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
}

function _canvasSwapStack(state, fromKey, toKey) {
  const from = state[fromKey];
  if (!from || from.length === 0) return;
  const snapshot = from.pop();
  const to = state[toKey];
  to.push(_canvasCaptureSnapshot(state));
  while (to.length > MAX_UNDO_DEPTH) to.shift();

  const selectedIds = state._selection ? new Set(Array.from(state._selection).map(n => n.id)) : null;
  state.model.nodes = snapshot.nodes.map(_cloneCanvasEntry);
  state.model.edges = snapshot.edges.map(_cloneCanvasEntry);
  if (snapshot._extra) state.model._extra = { ...snapshot._extra };
  else delete state.model._extra;

  if (selectedIds) {
    const nextSel = new Set(state.model.nodes.filter(n => selectedIds.has(n.id)));
    state._selection = nextSel.size ? nextSel : null;
  }
  if (state._selectedEdgeId && !state.model.edges.some(e => e.id === state._selectedEdgeId)) {
    state._selectedEdgeId = null;
  }
  state.editingNodeId = null;
  state.editingEdgeId = null;
  // The selection toolbar's buttons hold the replaced objects: rebuild it.
  state._lastMenuKey = '';
  if (state.model.nodes.length) _canvasRevealScene(state.leafId, state);
  drawCanvasScene(state);
  if (typeof _updateCanvasControlsUI === 'function') _updateCanvasControlsUI(state);
}
