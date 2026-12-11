/* ═══════════════════════════════════════════════════════
   JASPER UI — canvas_persistence.js
   Debounced serialization and file write-back for canvas views.
   ═══════════════════════════════════════════════════════ */

'use strict';

const canvasSaveTimers = new Map();
const CANVAS_SAVE_DELAY = 500;

// Tab ids whose file failed to read or parse (set by view_mounts.js). Their
// in-memory model is a placeholder, not the file's content, so writing it
// back would replace the original. Kept out of the tab object so the flag is
// never serialized into workspace.json.
const canvasLoadFailedTabs = new Set();

// Serialize the in-memory {nodes, edges} model back to a JSONCanvas JSON
// string for writing to the .canvas file. Preserves only the spec fields the
// normalizer kept (parseCanvasFile/_normalizeCanvasNode), so round-tripping
// doesn't accumulate unknown/forward-compat fields the parse silently dropped.
function serializeCanvasModel(canvasState) {
  return JSON.stringify({
    nodes: canvasState.model.nodes || [],
    edges: canvasState.model.edges || [],
  });
}

// Schedule a debounced save for `leafId`'s active canvas tab. Sets tab.dirty
// so the tab title shows the unsaved marker, then debounces
// saveActiveCanvasTab — mirroring editor_ui.js's onEditorDocChange. Called
// from canvas/interactions.js after each mutation (drag/resize/create).
function scheduleCanvasSave(leafId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (!tab || tab.path == null) return; // only vault-backed canvas files persist
  if (canvasLoadFailedTabs.has(tab.id)) return; // never overwrite an unreadable file
  if (!tab.dirty) {
    tab.dirty = true;
    renderTabs(leafId);
  }
  clearTimeout(canvasSaveTimers.get(leafId));
  canvasSaveTimers.set(leafId, setTimeout(() => saveActiveCanvasTab(tab.id, leafId), CANVAS_SAVE_DELAY));
}

// Debounced write target — mirrors editor_ui.js's saveActiveTab. Persists the
// canvas model and clears dirty. On failure the tab stays dirty and an error
// surfaces (so a retry on the next mutation or quit-flush can pick it up).
async function saveActiveCanvasTab(tabId, leafId) {
  const leaf = leafId ? findNodeById(state.workspace.root, leafId) : null;
  const tab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!tab || tab.path == null || !tab.dirty) return;
  if (canvasLoadFailedTabs.has(tab.id)) return;
  const canvasState = CANVAS_STATE.get(leafId);
  if (!canvasState) return;
  const snapshot = serializeCanvasModel(canvasState);
  try {
    await api.writeFile(tab.path, snapshot);
    // Only clear dirty if no newer mutation arrived; otherwise a later
    // debounce saves the newer state.
    if (serializeCanvasModel(canvasState) === snapshot) {
      tab.dirty = false;
      renderTabs(leaf.id);
    }
  } catch (err) {
    // Keep dirty=true so the next debounce / quit-flush retries.
    showToast(`Canvas save failed: ${err.message || err.code}`);
  }
}

// Flush a pending debounced canvas save for `leafId` immediately. Called from
// closeTabInLeaf (workspace.js) before the tab is removed — otherwise the
// queued setTimeout fires after the tab is gone and the last edit is lost.
// Mirrors editor_ui.js's flushPendingSave.
function flushCanvasSave(leafId) {
  const t = canvasSaveTimers.get(leafId);
  if (!t) return;
  clearTimeout(t);
  canvasSaveTimers.delete(leafId);
  const leaf = findNodeById(state.workspace.root, leafId);
  if (leaf && leaf.activeTabId) saveActiveCanvasTab(leaf.activeTabId, leafId);
}

// Immediately flush every pending debounced canvas write, cancelling all
// per-leaf timers. Walks the live workspace and saves EVERY dirty canvas tab,
// not just each leaf's active one: switching canvas tabs within the debounce
// window leaves the previous tab dirty with a live timer, and clearing timers
// here without saving it would drop that edit (mirrors flushEditorSavesNow).
// Called on app quit / vault switch. Mirrors editor_ui.js's flushEditorSavesNow.
function flushAllCanvasSavesNow() {
  canvasSaveTimers.forEach(t => clearTimeout(t));
  canvasSaveTimers.clear();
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
