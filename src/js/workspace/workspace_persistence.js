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
    _respawnFloatingWindows();
    if (typeof mountSidebarViews === 'function') mountSidebarViews();
    if (typeof loadBookmarks === 'function') loadBookmarks();
    // Vault switch: re-apply the new vault's CSS snippets.
    if (typeof applyCssSnippets === 'function') applyCssSnippets();
  } catch (err) {
    console.warn('[workspace] getWorkspace failed, keeping current layout:', err);
  }
}

// Re-spawn every floating window persisted from the last session (EH-0004).
// Each entry IS the bounds shape popOutLeaf recorded (x/y/width/height/
// maximized) plus its leaf `tree`, so it can be handed straight back to
// api.openFloatingLeaf unchanged. Only reached from the main window's boot
// path (_bootFloatingWindow never calls loadWorkspace), so a floating window
// never re-spawns its own siblings. Per-window failure is non-fatal and
// doesn't block the rest — one dead window shouldn't strand the others.
function _respawnFloatingWindows() {
  (state.workspace.floatingWindows || []).forEach(fw => {
    api.openFloatingLeaf(fw.tree, fw).catch(err => {
      console.warn('[workspace] re-spawn floating window failed:', err);
    });
  });
}

// Debounced flush to .jasper/workspace.json.
// No-op in a floating window (EH-0002): state.workspace there holds only the
// single handed-off leaf, and saving it would overwrite the vault's real
// multi-pane layout with that one leaf.
function requestSaveWorkspace() {
  if (!window.__TAURI__ || state.isFloatingWindow) return;
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = setTimeout(_flushWorkspaceToBackend, WORKSPACE_SAVE_DEBOUNCE_MS);
}

// Flush layout tree and state to backend.
function _flushWorkspaceToBackend() {
  return Promise.all([
    api.setWorkspace(serializeWorkspace(state.workspace)).catch(err => {
      if (!err || err.code !== 'NoVault') console.warn('[workspace] setWorkspace failed:', err);
    }),
    api.saveWorkspace().catch(err => {
      if (!err || err.code !== 'NoVault') console.warn('[workspace] saveWorkspace failed:', err);
    }),
  ]);
}

// Immediately flush any pending debounced workspace save.
// Same floating-window guard as requestSaveWorkspace — also reachable
// directly from registerCloseFlush()'s quit-time flush.
function flushWorkspaceNow() {
  if (!window.__TAURI__ || state.isFloatingWindow) return Promise.resolve();
  if (_workspaceSaveTimer === null) return Promise.resolve();
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = null;
  return _flushWorkspaceToBackend();
}
