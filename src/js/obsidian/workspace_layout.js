/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/workspace_layout.js
   `workspace.getLayout()` / `changeLayout()`: the open panes in the shape of
   Obsidian's workspace.json, and back. In Obsidian every tab is a leaf inside
   a `tabs` group; here a pane holds tabs, and the pane's WorkspaceLeaf stands
   for the tab it shows, so that tab is listed under the pane's id.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const MAX_DEPTH = 50;
  const groupId = pane => `${pane.id}-tabs`;
  const leafId = (pane, tab) => (tab.id === pane.activeTabId ? pane.id : tab.id);
  const panesOf = root => getAllLeafIds(root).map(id => findNodeById(root, id));

  function _tabState(tab) {
    const inner = { ...(tab.viewState || {}) };
    if (tab.path) inner.file = tab.path;
    if (tab.type === 'md') Object.assign(inner, { mode: tab.readingView ? 'preview' : 'source', source: !!tab.sourceMode });
    return { type: tab.type === 'md' ? 'markdown' : tab.type, state: inner, title: tab.title };
  }

  function _describe(node) {
    if (node.kind === 'split') {
      return {
        id: node.id,
        type: 'split',
        // Named after the divider in Obsidian, after the row of panes here.
        direction: node.direction === 'horizontal' ? 'vertical' : 'horizontal',
        children: node.children.map((child, i) => ({ ..._describe(child), dimension: node.sizes[i] })),
      };
    }
    return {
      id: groupId(node),
      type: 'tabs',
      currentTab: Math.max(0, node.tabs.findIndex(t => t.id === node.activeTabId)),
      children: node.tabs.map(t => ({
        id: leafId(node, t), type: 'leaf', ...(t.pinned ? { pinned: true } : {}), state: _tabState(t),
      })),
    };
  }

  function _describeSidebar(side, collapsed) {
    const children = [];
    window._iterateAllLeaves(leaf => {
      if (leaf._side === side) children.push({ id: leaf.id, type: 'leaf', state: leaf.getViewState() });
    });
    return { id: side, type: 'split', direction: 'horizontal', collapsed, children };
  }

  window._getPluginLayout = function () {
    const { root, activeLeafId } = state.workspace;
    const main = _describe(root);
    return {
      main: main.type === 'split' ? main : { id: 'main', type: 'split', direction: 'vertical', children: [main] },
      left: _describeSidebar('left', !state.leftPanelOpen),
      right: _describeSidebar('right', !state.rightPanelOpen),
      active: activeLeafId,
      lastOpenFiles: window.__pluginApp?.workspace?.getLastOpenFiles?.() || [],
    };
  };

  // Panes for `main`, or null when it holds no leaf. `kept` collects the tabs
  // that are open now and stay: same id, same view, same file.
  function _buildPanes(main, active, kept) {
    const openTabs = new Map();
    const oldPanes = new Map();
    for (const pane of panesOf(state.workspace.root)) {
      oldPanes.set(groupId(pane), pane.id);
      for (const t of pane.tabs) openTabs.set(leafId(pane, t), t);
    }
    let activePaneId = null;

    const toTab = leaf => {
      const vs = leaf.state || {};
      const inner = vs.state || {};
      const path = typeof inner.file === 'string' && inner.file ? inner.file : null;
      const type = vs.type === 'markdown' ? 'md' : vs.type;
      const open = openTabs.get(leaf.id);
      if (open && !kept.has(open) && open.type === type && (open.path || null) === path) {
        kept.add(open);
        return open;
      }
      const tab = createEmptyTab();
      if (type === 'empty' || !getView(type) || (type === 'md' && !path)) return tab;
      // null: read from disk when shown (see _deserializeTab).
      Object.assign(tab, { type, path, pinned: !!leaf.pinned, content: path ? null : '' });
      tab.title = path ? path.split('/').pop().replace(/\.(md|canvas|base)$/i, '') : (vs.title || type);
      if (type === 'md') {
        if (inner.mode === 'preview') tab.readingView = true;
        else if (inner.source) tab.sourceMode = true;
      } else {
        tab.icon = type;
        tab.viewState = inner;
      }
      return tab;
    };

    const toPane = (leaves, current, id) => {
      if (!leaves.length) return null;
      const tabs = leaves.map(toTab);
      const pane = createLeaf(tabs, (tabs[current] || tabs[0]).id);
      // Plugins hold a pane's WorkspaceLeaf: the same group stays the same leaf.
      if (oldPanes.has(id)) { pane.id = oldPanes.get(id); oldPanes.delete(id); }
      if (leaves.some(l => l.id === active)) activePaneId = pane.id;
      return pane;
    };

    const toNode = (node, depth) => {
      if (!node || typeof node !== 'object' || depth > MAX_DEPTH) return null;
      if (node.type === 'leaf') return toPane([node], 0, null);
      const list = Array.isArray(node.children) ? node.children : [];
      if (node.type === 'tabs') return toPane(list.filter(c => c?.type === 'leaf'), node.currentTab || 0, node.id);
      const built = list.map(c => [toNode(c, depth + 1), Number(c?.dimension)]).filter(([n]) => n);
      if (built.length < 2) return built[0]?.[0] || null;
      const total = built.reduce((sum, [, size]) => sum + size, 0);
      const sized = built.every(([, size]) => size > 0) && Number.isFinite(total);
      return createSplit(node.direction === 'horizontal' ? 'vertical' : 'horizontal',
        built.map(([n]) => n), sized ? built.map(([, size]) => (size / total) * 100) : undefined);
    };

    const root = toNode(main, 0);
    return root && { root, activePaneId: activePaneId || findFirstLeafId(root) };
  }

  // Save what the new layout closes, asking before text that cannot be saved is
  // dropped. False: the user kept a tab, or closed its pane meanwhile.
  async function _saveClosing(kept) {
    const agreed = new Set();
    const closing = t => !kept.has(t) && !agreed.has(t);
    for (let again = true; again;) {
      again = false;
      for (const pane of panesOf(state.workspace.root)) {
        let ok = false;
        const wait = closeWhenSaved(pane.id, closing, () => { ok = true; });
        if (wait) { again = true; await wait; }
        if (!ok) return false;
        // Still unsaved after a yes: that text goes, and is not asked about twice.
        for (const t of pane.tabs) if (closing(t) && t.dirty && !t._conflict) agreed.add(t);
      }
    }
    for (const t of agreed) t.dirty = false;
    return true;
  }

  // Replaces the main area. The sidebars' part of the layout is ignored: where
  // Jasper's own sidebar views go is the user's setting.
  window._changePluginLayout = async function (layout) {
    const ws = state.workspace;
    const kept = new Set();
    const next = _buildPanes(layout?.main, layout?.active, kept);
    if (!next || !(await _saveClosing(kept))) return;
    if (state.workspace !== ws || state.vaultSwitching) return;
    _disposeAllLeafViews();
    ws.root = next.root;
    ws.activeLeafId = next.activePaneId;
    renderWorkspaceTree();
    requestSaveWorkspace();
  };
})();
