/* ═══════════════════════════════════════════════════════
   JASPER UI — workspace_persistence.js
   Workspace layout load/save operations and debounced flushing.
   ═══════════════════════════════════════════════════════ */

'use strict';

const WORKSPACE_SAVE_DEBOUNCE_MS = 1000;
let _workspaceSaveTimer = null;

// Tear down every leaf's per-view state (CM6 editor, graph rAF + listeners,
// canvas, web viewer, plugin view) before state.workspace is REPLACED. Only
// _afterTreeMutation pruned these, and only for one closed leaf: swapping the
// whole tree (vault switch, external workspace.json reload) left the old
// leaves' editors, rAF loops and observers alive for the session. Pending
// saves are flushed by the disposers; callers flush or block them first.
function _disposeAllLeafViews() {
  if (!state.workspace || !state.workspace.root || typeof getAllLeafIds !== 'function') return;
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    try {
      if (typeof unmountEditor === 'function') unmountEditor(leafId);
      if (typeof disposeGraphLeaf === 'function') disposeGraphLeaf(leafId);
      if (typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
      if (typeof disposeWebViewerLeaf === 'function') disposeWebViewerLeaf(leafId);
      if (typeof window._unmountPluginViewInLeaf === 'function') window._unmountPluginViewInLeaf(leafId);
    } catch (err) {
      console.warn('[workspace] leaf dispose failed', leafId, err);
    }
  }
}

// Load the per-vault workspace split-tree from the backend after a vault opens.
async function loadWorkspace() {
  if (!window.__TAURI__) return;
  try {
    const doc = await api.getWorkspace();
    _disposeAllLeafViews(); // the outgoing tree's views (saves are blocked mid-switch)
    state.workspace = deserializeWorkspace(doc);
    _applyDefaultFileMode(state.workspace);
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

// Settings > Files and links > Default file to open: 'last' (default) keeps
// the restored tabs as-is; 'new_tab' restores them but focuses a fresh empty
// tab in the focused leaf. Needs state.vaultConfig, which every vault-open
// path loads before the workspace.
function _applyDefaultFileMode(ws) {
  const cfg = state.vaultConfig || {};
  if (cfg.default_file_mode !== 'new_tab' || !ws || !ws.root) return;
  const leaf = (ws.activeLeafId && findNodeById(ws.root, ws.activeLeafId)) || _firstLeaf(ws.root);
  if (!leaf || !Array.isArray(leaf.tabs)) return;
  const active = leaf.tabs.find(t => t.id === leaf.activeTabId);
  if (active && active.type === 'empty') return; // already on a blank tab
  const id = _nextWorkspaceId('tab');
  leaf.tabs.push({ id, title: 'New tab', type: 'empty' });
  leaf.activeTabId = id;
}

function _firstLeaf(node) {
  if (!node) return null;
  if (node.tabs) return node;
  for (const c of node.children || []) {
    const hit = _firstLeaf(c);
    if (hit) return hit;
  }
  return null;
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
  // Mid vault switch: the old layout must not reach the new vault's
  // workspace.json (see _prepareVaultSwitch in file_tree.js).
  if (state.vaultSwitching) return Promise.resolve();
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
