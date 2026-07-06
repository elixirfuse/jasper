/* ═══════════════════════════════════════════════════════
   JASPER UI — workspace_persistence.js
   Workspace layout load/save operations and debounced flushing.
   ═══════════════════════════════════════════════════════ */

'use strict';

const WORKSPACE_SAVE_DEBOUNCE_MS = 1000;
let _workspaceSaveTimer = null;

// Load the per-vault workspace split-tree from the backend after a vault opens.
async function loadWorkspace() {
  if (!window.__TAURI__) return;
  try {
    const doc = await api.getWorkspace();
    state.workspace = deserializeWorkspace(doc);
    setLeftPanel(!state.workspace.leftSidebar.collapsed, { silent: true });
    setRightPanel(!state.workspace.rightSidebar.collapsed, { silent: true });
  } catch (err) {
    console.warn('[workspace] getWorkspace failed, keeping current layout:', err);
  }
}

// Debounced flush to .jasper/workspace.json.
function requestSaveWorkspace() {
  if (!window.__TAURI__) return;
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = setTimeout(_flushWorkspaceToBackend, WORKSPACE_SAVE_DEBOUNCE_MS);
}

// Flush layout tree and state to backend.
function _flushWorkspaceToBackend() {
  return Promise.all([
    api.setWorkspace(serializeWorkspace(state.workspace)).catch(err => {
      console.warn('[workspace] setWorkspace failed:', err);
    }),
    api.saveWorkspace().catch(err => {
      console.warn('[workspace] saveWorkspace failed:', err);
    }),
  ]);
}

// Immediately flush any pending debounced workspace save.
function flushWorkspaceNow() {
  if (!window.__TAURI__) return Promise.resolve();
  if (_workspaceSaveTimer === null) return Promise.resolve();
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = null;
  return _flushWorkspaceToBackend();
}
