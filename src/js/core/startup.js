/* ═══════════════════════════════════════════════════════
   JASPER UI — startup.js
   Fast workspace-first startup:
   1. Paint chrome (top-level file tree + pane/tab layout) from the per-device
      startup snapshot BEFORE open_vault returns, then reconcile with the real
      tree and workspace once it does.
   2. Status-bar indicator for the background metadata index build
      (vault://index-progress / vault://index-ready), hidden once ready.
   Loaded after views.js/file_tree.js/workspace.js (uses their globals) and
   before main.js (which calls bootOpenVault / registerIndexStatusListener).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Command wrappers live with their only callers; same error contract as api.js.
Object.assign(api, {
  // Validated startup snapshot { v, tree, workspace } for a registered vault,
  // or null. Needs no open vault (read before open_vault).
  getStartupSnapshot(vaultId) {
    return window.__TAURI__.core.invoke('get_startup_snapshot', { vaultId })
      .catch(err => { throw _normaliseError(err); });
  },

  // { generation, done, total, indexing } for the background index build.
  getIndexStatus() {
    return window.__TAURI__.core.invoke('get_index_status')
      .catch(err => { throw _normaliseError(err); });
  },
});

// ── Index-status indicator ──────────────────────────────
// Highest generation seen / finished. Events from a superseded build (vault
// switched mid-build) and a late poll answer for an already-finished build are
// dropped by these two counters.
const _indexState = { generation: 0, readyGen: 0 };

// phase: 'opening' (open_vault in flight) | 'indexing' | 'ready'.
function setIndexStatus(phase, done, total) {
  const el = $('index-status');
  if (!el) return;
  if (phase === 'ready') {
    el.classList.add('hidden');
    el.textContent = '';
    el.removeAttribute('data-i18n-text');
    return;
  }
  if (phase === 'opening') {
    el.textContent = I18n.t('status.opening_vault');
  } else {
    el.textContent = I18n.t('status.indexing', { done: Number(done) || 0, total: Number(total) || 0 });
  }
  el.title = I18n.t('status.indexing_title');
  el.dataset.phase = phase;
  el.classList.remove('hidden');
}

function _onIndexProgress(p) {
  if (!p || typeof p.generation !== 'number') return;
  if (p.generation < _indexState.generation || p.generation <= _indexState.readyGen) return;
  _indexState.generation = p.generation;
  if (!p.indexing) {
    _onIndexReady(p);
    return;
  }
  setIndexStatus('indexing', p.done, p.total);
}

function _onIndexReady(p) {
  if (!p || typeof p.generation !== 'number') return;
  if (p.generation < _indexState.generation || p.generation <= _indexState.readyGen) return;
  _indexState.generation = p.generation;
  _indexState.readyGen = p.generation;
  setIndexStatus('ready');
  // Index-dependent views were served partial results while indexing;
  // re-query them now that the full index exists.
  if (typeof updateBacklinkCount === 'function') updateBacklinkCount();
  if (typeof renderBacklinksPanel === 'function') renderBacklinksPanel();
  if (typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
  _rerenderIndexedLeaves();
  // Only when a plugin uses it: the snapshot is the whole vault's metadata
  // (about 30 MB of JSON for 10,000 notes), parsed into this page each time.
  if (window.__pluginApp?._metadataSnapshotWanted && window.__pluginApp.metadataCache
      && typeof api.getVaultMetadataSnapshot === 'function') {
    api.getVaultMetadataSnapshot()
      .then(snap => window.__pluginApp?.metadataCache?._loadSnapshot?.(snap))
      .catch(() => {});
  }
}

// Graph and Bases views restored at boot were mounted from a partial index;
// re-mount the visible ones (same path as a tab switch). Text tabs are left
// alone so an open editor is never torn down.
const _INDEX_BACKED_VIEWS = new Set(['graph', 'base']);
function _rerenderIndexedLeaves() {
  if (typeof renderEditorForActiveTab !== 'function' || !state.workspace) return;
  getAllLeafIds(state.workspace.root).forEach(id => {
    const leaf = findNodeById(state.workspace.root, id);
    const tab = leaf && leaf.tabs.find(t => t.id === leaf.activeTabId);
    if (!tab || !_INDEX_BACKED_VIEWS.has(tab.type)) return;
    try { renderEditorForActiveTab(id); } catch (err) { console.warn('[startup] re-render after index failed', err); }
  });
}

// Subscribe once at boot, BEFORE the first open_vault, so the first progress
// events of the auto-opened vault are not missed. Later vault switches (vault
// manager, CLI) reuse the same subscription.
function registerIndexStatusListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  listenThisWindow('vault://index-progress', e => _onIndexProgress(e && e.payload));
  listenThisWindow('vault://index-ready', e => _onIndexReady(e && e.payload));
}

// Catch up on state emitted before the listener was live (e.g. a tiny vault
// whose build finished before open_vault's promise resolved).
async function syncIndexStatus() {
  let p;
  try {
    p = await api.getIndexStatus();
  } catch (_) {
    setIndexStatus('ready'); // outside Tauri: nothing will ever report progress
    return;
  }
  // Not indexing (e.g. the ready event already arrived, or a same-vault reopen
  // that started no build): always clear the "opening" phase.
  if (p && p.indexing === false && p.generation <= _indexState.readyGen) {
    setIndexStatus('ready');
    return;
  }
  _onIndexProgress(p);
}

// ── Startup snapshot pre-paint ──────────────────────────
// Defensive client-side shape check on top of the backend's validation.
function _snapshotTreeToVault(tree) {
  if (!Array.isArray(tree)) return [];
  return tree
    .filter(n => n && (n.kind === 'file' || n.kind === 'folder')
      && typeof n.name === 'string' && n.name && n.rel_path === n.name)
    .slice(0, 500)
    .map(n => ({
      type: n.kind,
      name: n.name,
      rel_path: n.rel_path,
      depth: 0,
      open: n.kind === 'folder' ? false : undefined,
    }));
}

// Pane + tab-strip skeleton only: renderWorkspaceTree() would also mount each
// active tab's content, which reads files and needs the vault to be open.
function _renderWorkspaceSkeleton() {
  const mount = $('workspace-root-mount');
  if (!mount || typeof _buildWorkspaceNode !== 'function') return;
  mount.innerHTML = '';
  mount.appendChild(_buildWorkspaceNode(state.workspace.root));
  document.body.classList.toggle('layout-unsplit', state.workspace.root.kind === 'leaf');
  getAllLeafIds(state.workspace.root).forEach(id => {
    try { renderTabs(id); } catch (_) { /* skeleton is best-effort */ }
  });
}

// Paint chrome from a snapshot. Returns true when something was painted.
// body.startup-snapshot keeps the painted tree/tabs inert (CSS) until the real
// vault is open: clicking them would read files that cannot be read yet.
function paintStartupSnapshot(snap) {
  if (!snap || typeof snap !== 'object') return false;
  VAULT = _snapshotTreeToVault(snap.tree);
  if (snap.workspace && typeof deserializeWorkspace === 'function') {
    state.workspace = deserializeWorkspace(snap.workspace);
    // Floating windows are re-spawned from the real workspace, never here.
    state.workspace.floatingWindows = [];
    if (typeof setLeftPanel === 'function') setLeftPanel(!state.workspace.leftSidebar.collapsed, { silent: true });
    if (typeof setRightPanel === 'function') setRightPanel(!state.workspace.rightSidebar.collapsed, { silent: true });
  }
  document.body.classList.add('startup-snapshot');
  _renderWorkspaceSkeleton();
  renderFileTree();
  return true;
}

// Replace the snapshot tree with the real one, keeping any folder the user
// already expanded in the pre-paint (none today: the snapshot is inert).
function reconcileVaultTree(nodes) {
  const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
  VAULT = (nodes || []).map(n => toVaultNode(n, openFolders));
  renderFileTree();
}

// open_vault failed after a pre-paint: drop the painted chrome so the
// no-vault fallback (vault manager) is not drawn over a phantom layout.
function _clearStartupSnapshot() {
  VAULT = [];
  if (typeof state !== 'undefined') state.vaultOpen = false;
  if (typeof updateVaultNameLabel === 'function') updateVaultNameLabel(null);
  if (typeof createEmptyWorkspace === 'function') state.workspace = createEmptyWorkspace();
  document.body.classList.remove('startup-snapshot');
  _renderWorkspaceSkeleton();
  renderFileTree();
}

// The cold-start open sequence: snapshot pre-paint -> open_vault -> real tree
// -> per-vault config + real workspace render -> index status catch-up.
async function bootOpenVault(target) {
  let painted = false;
  try {
    painted = paintStartupSnapshot(await api.getStartupSnapshot(target.id));
  } catch (err) {
    console.warn('[startup] snapshot unavailable:', err);
  }
  setIndexStatus('opening');
  let nodes;
  try {
    nodes = await api.openVault(target.id);
  } catch (err) {
    if (painted) _clearStartupSnapshot();
    setIndexStatus('ready');
    throw err;
  }
  state.activeVaultId = target.id;
  state.activeVaultPath = target.path;
  state.vaultOpen = true;
  if (typeof updateVaultNameLabel === 'function') updateVaultNameLabel(target.path);
  reconcileVaultTree(nodes);
  // Loads appearance, hotkeys and the REAL workspace, then renderWorkspaceTree
  // (which mounts tab content now that files are readable).
  await _loadAndApplyVaultConfig();
  document.body.classList.remove('startup-snapshot');
  await syncIndexStatus();
}
