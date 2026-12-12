/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/workspace_bridge.js
   Connects Obsidian's `app.workspace` and `registerView` to Jasper's
   live workspace tree, sidebars, context menus, and events.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const _rootLeaves = new Map();       // jasperLeafId -> WorkspaceLeaf
  const _sidebarLeaves = new Map();    // viewType -> { leaf, side, tabEl, panelEl }
  const _mountedRootViews = new Map(); // jasperLeafId -> { viewType, view, leaf }

  let _lastActiveLeafId = null;
  let _lastActiveFilePath = null;

  function _app() {
    return window.__pluginApp || null;
  }

  function _toObsidianType(tabType) {
    return tabType === 'md' ? 'markdown' : tabType;
  }

  function _toJasperType(obsType) {
    return obsType === 'markdown' ? 'md' : obsType;
  }

  function _getOrCreateRootLeaf(jasperLeafId) {
    if (!jasperLeafId) return null;
    let leaf = _rootLeaves.get(jasperLeafId);
    if (!leaf) {
      leaf = new WorkspaceLeaf(_app(), jasperLeafId, { side: null });
      _rootLeaves.set(jasperLeafId, leaf);
    }
    return leaf;
  }

  window._getRootLeafById = _getOrCreateRootLeaf;

  function _allRootLeaves() {
    if (typeof getAllLeafIds !== 'function' || !state?.workspace?.root) return [];
    const ids = getAllLeafIds(state.workspace.root);
    const idSet = new Set(ids);
    for (const k of _rootLeaves.keys()) {
      if (!idSet.has(k)) _rootLeaves.delete(k);
    }
    return ids.map(_getOrCreateRootLeaf).filter(Boolean);
  }

  function _allLeaves() {
    return [..._allRootLeaves(), ...Array.from(_sidebarLeaves.values()).map(e => e.leaf)];
  }

  function _mountItemViewIntoHost(hostEl, view, leaf, viewState) {
    hostEl.innerHTML = '';
    hostEl.appendChild(view.containerEl);
    if (typeof view.load === 'function') view.load();
    const res = typeof view.onOpen === 'function' ? view.onOpen() : null;
    const finish = () => {
      if (viewState && typeof view.setState === 'function') {
        return Promise.resolve(view.setState(viewState.state || {}, { history: false }));
      }
      return undefined;
    };
    if (res && typeof res.then === 'function') return res.then(finish);
    return Promise.resolve(finish());
  }

  function _unmountRootPluginView(jasperLeafId) {
    const mounted = _mountedRootViews.get(jasperLeafId);
    if (!mounted) return;
    _mountedRootViews.delete(jasperLeafId);
    try { mounted.view.onClose?.(); } catch (err) { console.warn('[plugins] view.onClose threw', err); }
    try { mounted.view.unload?.(); } catch (err) { console.warn('[plugins] view.unload threw', err); }
    if (mounted.leaf) mounted.leaf._view = null;
  }

  function _mountSidebarPluginView(leaf, viewState) {
    const type = viewState.type;
    const creator = _app()?.viewRegistry?.getViewCreator?.(type)
      || (typeof viewRegistry !== 'undefined' ? viewRegistry.get(type)?._creator : null);
    if (typeof creator !== 'function') return Promise.resolve();

    const side = leaf._side === 'left' ? 'left' : 'right';
    const view = creator(leaf);
    leaf._view = view;

    const existing = _sidebarLeaves.get(type);
    if (existing && existing.panelEl) {
      existing.leaf = leaf;
      return _mountItemViewIntoHost(
        existing.panelEl.querySelector('[data-role="sidebar-body"]') || existing.panelEl,
        view,
        leaf,
        viewState
      );
    }

    const panelId = 'panel-plugin-' + type;
    const title = view.getDisplayText?.() || type;
    const iconId = view.getIcon?.() || 'layout';

    const panelEl = document.createElement('div');
    panelEl.className = 'panel-view sidebar-view plugin-sidebar-view';
    panelEl.id = panelId;
    panelEl.setAttribute('role', 'region');
    panelEl.setAttribute('aria-label', title);

    const bodyEl = document.createElement('div');
    bodyEl.className = 'sidebar-view-body plugin-sidebar-body';
    bodyEl.dataset.role = 'sidebar-body';
    panelEl.appendChild(bodyEl);

    let tabEl = null;
    if (side === 'right') {
      const tabsBar = document.querySelector('#right-panel .right-panel-tabs');
      if (tabsBar) {
        tabEl = document.createElement('button');
        tabEl.className = 'right-panel-tab';
        tabEl.dataset.rightPanel = 'plugin-' + type;
        tabEl.title = title;
        tabEl.setAttribute('aria-label', title);
        if (typeof setIcon === 'function') setIcon(tabEl, iconId);
        if (!tabEl.firstChild) tabEl.textContent = title.charAt(0).toUpperCase() || '?';
        tabsBar.appendChild(tabEl);
      }
      document.getElementById('right-panel')?.appendChild(panelEl);
      if (viewState.active) {
        if (typeof setRightPanel === 'function') setRightPanel(true);
        if (typeof switchRightPanelView === 'function') switchRightPanelView('plugin-' + type);
      }
    } else {
      const leftBar = document.querySelector('.header-left');
      if (leftBar) {
        tabEl = document.createElement('button');
        tabEl.className = 'header-icon';
        tabEl.dataset.panel = 'plugin-' + type;
        tabEl.dataset.action = 'toggle-panel';
        tabEl.title = title;
        tabEl.setAttribute('aria-label', title);
        if (typeof setIcon === 'function') setIcon(tabEl, iconId);
        if (!tabEl.firstChild) tabEl.textContent = title.charAt(0).toUpperCase() || '?';
        leftBar.appendChild(tabEl);
      }
      document.getElementById('left-panel')?.appendChild(panelEl);
      if (viewState.active && typeof setLeftPanel === 'function') {
        setLeftPanel(true);
      }
    }

    _sidebarLeaves.set(type, { leaf, side, tabEl, panelEl });
    const mounted = _mountItemViewIntoHost(bodyEl, view, leaf, viewState);
    _app()?.workspace?.trigger?.('layout-change');
    return mounted;
  }

  window._applyPluginViewState = async function _applyPluginViewState(leaf, viewState, _eState) {
    if (!leaf || !viewState?.type) return;
    if (leaf._side === 'left' || leaf._side === 'right') {
      await _mountSidebarPluginView(leaf, viewState);
      return;
    }
    const jasperLeafId = leaf._jasperLeafId;
    const jLeaf = jasperLeafId && typeof findNodeById === 'function' && state?.workspace
      ? findNodeById(state.workspace.root, jasperLeafId)
      : null;
    if (!jLeaf) return;

    const jType = _toJasperType(viewState.type);
    if (jType === 'md' && viewState.state?.file) {
      await leaf.openFile(viewState.state.file);
      return;
    }
    const title = viewState.state?.title || viewState.type;
    const id = typeof _nextWorkspaceId === 'function' ? _nextWorkspaceId('tab-plugin') : ('tab-' + Date.now());
    jLeaf.tabs.push({ id, title, type: jType, icon: jType, viewState: viewState.state || {} });
    jLeaf.activeTabId = id;
    if (typeof renderTabs === 'function') renderTabs(jasperLeafId);
    if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(jasperLeafId);
    if (typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
  };

  window._detachPluginLeaf = function _detachPluginLeaf(leaf) {
    if (!leaf) return;
    for (const [type, entry] of _sidebarLeaves.entries()) {
      if (entry.leaf === leaf) {
        entry.tabEl?.remove();
        entry.panelEl?.remove();
        _sidebarLeaves.delete(type);
        return;
      }
    }
    if (leaf._jasperLeafId) {
      _unmountRootPluginView(leaf._jasperLeafId);
    }
  };

  window._unmountPluginViewInLeaf = _unmountRootPluginView;

  // Register a plugin viewCreator into Jasper's dynamic view_registry.js so
  // main-pane tabs with `tab.type === type` mount the plugin's ItemView.
  window.registerView = function _registerPluginView(type, viewCreator) {
    if (!type || typeof viewCreator !== 'function') return;
    if (typeof viewRegistry === 'undefined') return;
    viewRegistry.set(type, {
      _isPluginView: true,
      _creator: viewCreator,
      icon: null,
      mount(leafId, tab) {
        _unmountRootPluginView(leafId);
        const editorContent = typeof _leafEl === 'function' ? _leafEl(leafId, 'editor-content') : null;
        const viewPlugin = typeof _leafEl === 'function' ? _leafEl(leafId, 'view-plugin') : null;
        const titleEl = typeof _leafEl === 'function' ? _leafEl(leafId, 'active-file-title') : null;
        editorContent?.classList.add('hidden');
        if (typeof unmountEditor === 'function') unmountEditor(leafId);
        if (typeof _teardownGraph === 'function') _teardownGraph(leafId);
        if (typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
        if (!viewPlugin) return;
        viewPlugin.classList.remove('hidden');

        const leaf = _getOrCreateRootLeaf(leafId);
        const view = viewCreator(leaf);
        leaf._view = view;
        _mountedRootViews.set(leafId, { viewType: type, view, leaf });
        const displayTitle = view.getDisplayText?.() || tab.title || type;
        if (titleEl) titleEl.textContent = displayTitle;
        if (tab.title !== displayTitle) {
          tab.title = displayTitle;
          if (typeof renderTabs === 'function') renderTabs(leafId);
        }
        _mountItemViewIntoHost(viewPlugin, view, leaf, { type, state: tab.viewState || {} });
      },
      unmount(leafId) {
        _unmountRootPluginView(leafId);
      },
    });
  };

  window.unregisterView = function _unregisterPluginView(type) {
    for (const [leafId, mounted] of _mountedRootViews.entries()) {
      if (mounted.viewType === type) _unmountRootPluginView(leafId);
    }
    const sideEntry = _sidebarLeaves.get(type);
    if (sideEntry) {
      sideEntry.leaf.detach();
    }
    if (typeof viewRegistry !== 'undefined') {
      const existing = viewRegistry.get(type);
      if (existing && existing._isPluginView) viewRegistry.delete(type);
    }
  };

  // ── Workspace query hooks ──────────────────────────────────────────────

  window._getActiveFile = function (app) {
    const a = app || _app();
    const tab = typeof _activeTab === 'function' ? _activeTab() : null;
    if (!tab || !tab.path || !a?.vault) return null;
    return new TFile(a.vault, tab.path);
  };

  window._getActiveViewOfType = function (type) {
    const leaf = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    if (!leaf) return null;
    const wsLeaf = _getOrCreateRootLeaf(leaf.id);
    const view = wsLeaf?.view || null;
    if (!view) return null;
    if (!type) return view;
    if (typeof type === 'string') {
      return view.getViewType?.() === type ? view : null;
    }
    if (typeof type === 'function') {
      return view instanceof type ? view : null;
    }
    return null;
  };

  window._getLeavesOfType = function (viewType) {
    const target = String(viewType || '');
    const out = [];
    for (const leaf of _allLeaves()) {
      const t = leaf.getViewState().type;
      if (t === target || _toObsidianType(t) === target) {
        out.push(leaf);
      }
    }
    return out;
  };

  window._getLeaf = function (newLeaf) {
    const active = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    if (!active) return _allRootLeaves()[0] || null;
    if (newLeaf === 'split' && typeof splitLeaf === 'function' && state?.workspace) {
      const newId = splitLeaf(state.workspace, active.id, 'vertical');
      if (typeof renderWorkspaceTree === 'function') renderWorkspaceTree();
      return _getOrCreateRootLeaf(newId);
    }
    if (newLeaf === true || newLeaf === 'tab') {
      const id = typeof _nextWorkspaceId === 'function' ? _nextWorkspaceId('tab') : ('tab-' + Date.now());
      active.tabs.push({ id, title: 'New tab', type: 'empty' });
      active.activeTabId = id;
      if (typeof renderTabs === 'function') renderTabs(active.id);
      if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(active.id);
    }
    return _getOrCreateRootLeaf(active.id);
  };

  window._getRightLeaf = function (split) {
    void split;
    const leaf = new WorkspaceLeaf(_app(), null, { side: 'right' });
    return leaf;
  };

  window._getLeftLeaf = function (split) {
    void split;
    const leaf = new WorkspaceLeaf(_app(), null, { side: 'left' });
    return leaf;
  };

  window._iterateRootLeaves = function (callback) {
    if (typeof callback !== 'function') return;
    for (const leaf of _allRootLeaves()) callback(leaf);
  };

  window._iterateAllLeaves = function (callback) {
    if (typeof callback !== 'function') return;
    for (const leaf of _allLeaves()) callback(leaf);
  };

  window._setActiveLeaf = function (leaf) {
    if (!leaf) return;
    if (leaf._jasperLeafId && state?.workspace) {
      state.workspace.activeLeafId = leaf._jasperLeafId;
      window._emitWorkspaceActiveChange?.();
    } else if (leaf._side) {
      const type = leaf.getViewState().type;
      if (leaf._side === 'right' && typeof setRightPanel === 'function') {
        setRightPanel(true);
        if (typeof switchRightPanelView === 'function') switchRightPanelView('plugin-' + type);
      } else if (leaf._side === 'left' && typeof setLeftPanel === 'function') {
        setLeftPanel(true);
      }
    }
  };

  window._revealLeaf = function (leaf) {
    window._setActiveLeaf(leaf);
  };

  window._detachLeavesOfType = function (viewType) {
    for (const leaf of window._getLeavesOfType(viewType)) {
      leaf.detach();
    }
  };

  window._openLinkText = async function (linktext, sourcePath, newLeaf) {
    const a = _app();
    const dest = a?.metadataCache?.getFirstLinkpathDest?.(linktext, sourcePath || '');
    const leaf = window._getLeaf(newLeaf);
    if (dest && leaf) {
      await leaf.openFile(dest);
    }
  };

  // Emit `active-leaf-change` and `file-open` when the focused leaf or active
  // file changes. Called on tab switch, file open, tab close, and after boot.
  window._emitWorkspaceActiveChange = function _emitWorkspaceActiveChange(force) {
    const ws = _app()?.workspace;
    if (!ws) return;
    const active = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    const tab = active ? active.tabs.find(t => t.id === active.activeTabId) : null;
    const leafId = active?.id || null;
    const filePath = tab?.path || null;

    if (force || leafId !== _lastActiveLeafId) {
      _lastActiveLeafId = leafId;
      const wsLeaf = leafId ? _getOrCreateRootLeaf(leafId) : null;
      ws.trigger('active-leaf-change', wsLeaf);
    }
    if (force || filePath !== _lastActiveFilePath) {
      _lastActiveFilePath = filePath;
      const file = filePath && _app()?.vault ? new TFile(_app().vault, filePath) : null;
      ws.trigger('file-open', file);
    }
  };
})();
