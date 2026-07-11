/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_undo.js
   Undo and redo logic for canvas scene mutations.
   ═══════════════════════════════════════════════════════ */

'use strict';

const MAX_UNDO_DEPTH = 50;

// Clone the current nodes + edges arrays (shallow clone of each object) so undo
// can restore exact positions. Returns the snapshot WITHOUT pushing it — the
// caller captures a pre-mutation snapshot at gesture start and only commits it
// (via _canvasPushSnapshot) once the gesture actually mutates something, so a
// bare click/pan doesn't pollute the undo stack.
function _canvasCaptureSnapshot(state) {
  const nodes = (state.model.nodes || []).map(n => ({ ...n }));
  const edges = (state.model.edges || []).map(e => ({ ...e }));
  return { nodes, edges };
}

// Push a captured snapshot onto the undo stack, cap it, and clear redo (a new
// mutation invalidates the redo chain).
function _canvasPushSnapshot(state, snapshot) {
  state._undoStack ||= [];
  state._redoStack ||= [];
  state._undoStack.push(snapshot);
  while (state._undoStack.length > MAX_UNDO_DEPTH) state._undoStack.shift();
  state._redoStack.length = 0;
}

// Capture-and-commit in one step. Use ONLY when the caller knows a mutation is
// happening right now (e.g. dblclick-create) — for drag/resize gestures capture
// at start and push at end (didDrag) instead, so no-op clicks don't snapshot.
function _canvasSnapshot(state) {
  _canvasPushSnapshot(state, _canvasCaptureSnapshot(state));
}

// Pop the latest snapshot from the undo stack (or the redo stack) and
// restore it. Pushes the current state to the opposite stack so the
// operation is reversible.
function _canvasUndo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state) return;
  if (!state._undoStack || state._undoStack.length === 0) return;
  _canvasSwapStack(state, '_undoStack', '_redoStack');
  // Restored model differs from disk — persist it (debounced).
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
}

function _canvasRedo(leafId) {
  const state = _canvasStateFor(leafId);
  if (!state) return;
  if (!state._redoStack || state._redoStack.length === 0) return;
  _canvasSwapStack(state, '_redoStack', '_undoStack');
  if (typeof scheduleCanvasSave === 'function') scheduleCanvasSave(leafId);
}

function _canvasSwapStack(state, fromKey, toKey) {
  const from = state[fromKey];
  if (!from || from.length === 0) return;
  const snapshot = from.pop();
  // Push current state to the opposite stack.
  const to = state[toKey];
  to.push({
    nodes: (state.model.nodes || []).map(n => ({ ...n })),
    edges: (state.model.edges || []).map(e => ({ ...e })),
  });
  while (to.length > MAX_UNDO_DEPTH) to.shift();
  // Restore snapshot.
  state.model.nodes = snapshot.nodes.map(n => ({ ...n }));
  state.model.edges = snapshot.edges.map(e => ({ ...e }));
  drawCanvasScene(state);
}
