/* ═══════════════════════════════════════════════════════
   JASPER UI — workspace_layouts.js
   Named layouts (the Workspaces core plugin), kept in the vault config
   under `saved_workspaces` as { name: serialized workspace }.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _savedLayouts() {
  const all = state.vaultConfig && state.vaultConfig.saved_workspaces;
  return all && typeof all === 'object' && !Array.isArray(all) ? all : {};
}

async function _workspacesEnabled() {
  const states = await api.getCorePlugins().catch(() => null);
  if (states && states.workspaces) return true;
  showToast(I18n.t('workspaces.disabled'));
  return false;
}

async function _storeLayouts(layouts) {
  try {
    // Rejected above 64 KB, so write before touching local state.
    await api.setVaultConfig('saved_workspaces', layouts);
    await api.saveVaultConfig();
    state.vaultConfig = Object.assign({}, state.vaultConfig, { saved_workspaces: layouts });
    return true;
  } catch (err) {
    showToast(I18n.t('workspaces.save_failed'));
    console.warn('[workspaces] save failed:', err);
    return false;
  }
}

async function saveWorkspaceLayout() {
  if (!(await _workspacesEnabled())) return;
  const name = ((await showPromptDialog(I18n.t('workspaces.name_prompt'))) || '').trim();
  if (!name) return;
  const { root, activeLeafId, leftSidebar, rightSidebar } = serializeWorkspace(state.workspace);
  const layout = { root, activeLeafId, leftSidebar, rightSidebar };
  await _storeLayouts(Object.assign({}, _savedLayouts(), { [name]: layout }));
}

async function applyWorkspaceLayout(name) {
  const layout = _savedLayouts()[name];
  if (!layout) return;
  // Every pane is about to be replaced, so save first and keep the current
  // layout if any note could not be written.
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    const leaf = findNodeById(state.workspace.root, leafId);
    const dirty = leaf.tabs.filter(t => t.dirty && t.path && t.type !== 'canvas');
    await Promise.all(dirty.map(t => saveActiveTab(t.id, leafId)));
    if (dirty.some(t => t.dirty)) return;
  }
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    unmountEditor(leafId);
    disposeGraphLeaf(leafId);
    disposeCanvasLeaf(leafId);
    if (typeof disposeWebViewerLeaf === 'function') disposeWebViewerLeaf(leafId);
  }
  const floatingWindows = state.workspace.floatingWindows;
  state.workspace = deserializeWorkspace(layout);
  state.workspace.floatingWindows = floatingWindows;
  setLeftPanel(!state.workspace.leftSidebar.collapsed, { silent: true });
  setRightPanel(!state.workspace.rightSidebar.collapsed, { silent: true });
  renderWorkspaceTree();
  if (typeof mountSidebarViews === 'function') mountSidebarViews();
  requestSaveWorkspace();
}

async function _pickWorkspaceLayout(onPick) {
  if (!(await _workspacesEnabled())) return;
  const names = Object.keys(_savedLayouts()).sort();
  if (!names.length) { showToast(I18n.t('workspaces.none')); return; }
  showContextMenu(window.innerWidth / 2 - 100, 120,
    names.map(name => ({ label: name, action: () => onPick(name) })));
}

function loadWorkspaceLayout() {
  return _pickWorkspaceLayout(applyWorkspaceLayout);
}

function deleteWorkspaceLayout() {
  return _pickWorkspaceLayout(name => {
    const layouts = Object.assign({}, _savedLayouts());
    delete layouts[name];
    _storeLayouts(layouts);
  });
}
