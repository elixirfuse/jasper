/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/workspace_bridge.js
   Connects Obsidian's `app.workspace` and `registerView` to Jasper's
   live workspace tree, sidebars, context menus, and events.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const _rootLeaves = new Map();       // jasperLeafId -> WorkspaceLeaf
  const _sidebarLeaves = new Map();    // viewType -> { leaf, leaves, side, tabEl, panelEl, mounted }
  const _mountedRootViews = new Map(); // jasperLeafId -> { viewType, view, leaf }

  let _lastActiveLeafId = null;
  let _lastActiveTabId = null;
  let _lastActiveMode = null;
  let _lastActiveFilePath = null;

  function _app() {
    return window.__pluginApp || null;
  }

  function _toObsidianType(tabType) {
    return { md: 'markdown', base: 'bases' }[tabType] || tabType;
  }

  window._toObsidianViewType = _toObsidianType;

  function _toJasperType(obsType) {
    return { markdown: 'md', bases: 'base' }[obsType] || obsType;
  }

  function _getOrCreateRootLeaf(jasperLeafId) {
    if (!jasperLeafId) return null;
    let leaf = _rootLeaves.get(jasperLeafId);
    if (!leaf) {
      // Every editor mount lands here (`_syncEditorMetaFields`), and a closed
      // leaf's id never comes back, so without this sweep the map kept every
      // leaf ever opened, each holding its last (destroyed) editor's DOM.
      _pruneRootLeaves(jasperLeafId);
      leaf = new WorkspaceLeaf(_app(), jasperLeafId, { side: null });
      _rootLeaves.set(jasperLeafId, leaf);
    }
    return leaf;
  }

  window._getRootLeafById = _getOrCreateRootLeaf;

  // Drop entries for leaves no longer in the workspace tree. Returns the live
  // ids, or null when there is no tree to check against (nothing is dropped).
  function _pruneRootLeaves(keepId) {
    if (typeof getAllLeafIds !== 'function' || !state?.workspace?.root) return null;
    const ids = getAllLeafIds(state.workspace.root);
    const idSet = new Set(ids);
    for (const k of _rootLeaves.keys()) {
      if (k !== keepId && !idSet.has(k)) _rootLeaves.delete(k);
    }
    return ids;
  }

  function _allRootLeaves() {
    const ids = _pruneRootLeaves(null);
    if (!ids) return [];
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

  // Run a view's closing hooks in Obsidian's order: onUnloadFile, onClose,
  // unload. At once, unless a save is still running for a view that has its own
  // onUnloadFile, or that hook is async: then it returns a promise.
  function _closeView(view, saved) {
    const close = () => {
      try { view.onClose?.(); } catch (err) { console.warn('[plugins] view.onClose threw', err); }
      try { view.unload?.(); } catch (err) { console.warn('[plugins] view.unload threw', err); }
    };
    const warn = err => console.warn('[plugins] view.onUnloadFile failed', err);
    const hooked = view._openedFile && view.onUnloadFile !== FileView.prototype.onUnloadFile;
    if (!hooked) { close(); return saved || null; }
    if (saved) return saved.then(() => view._unloadFile()).catch(warn).then(close);
    let pending = null;
    try { pending = view._unloadFile(); } catch (err) { warn(err); }
    if (typeof pending?.then === 'function') return pending.then(null, warn).then(close);
    close();
    return null;
  }

  function _unmountRootPluginView(jasperLeafId) {
    const mounted = _mountedRootViews.get(jasperLeafId);
    if (!mounted) return;
    _mountedRootViews.delete(jasperLeafId);
    // A debounced TextFileView save must land now: onClose may clear the data
    // the timer would otherwise write 500ms later.
    const view = mounted.view;
    let saved = null;
    const tab = view._hostTab?.();
    if (view._saveTimer) {
      clearTimeout(view._saveTimer);
      view._saveTimer = null;
      // requestSave marked the tab unsaved; clean again means the text was
      // dropped on purpose (its file was deleted).
      if (!tab || tab.dirty) saved = Promise.resolve(view.save?.()).catch(err => console.warn('[plugins] view.save failed', err));
      else view._textDropped = true;
    }
    // The tab was closed over text the user chose to lose. Dropped text must not
    // be written after all by onUnloadFile, which usually saves.
    if (!saved && tab?.dirty && !findNodeById(state.workspace.root, jasperLeafId)?.tabs.includes(tab)) view._textDropped = true;
    const closed = _closeView(view, saved);
    if (mounted.leaf) mounted.leaf._view = null;
    return closed;
  }

  // Several leaves can stand for one sidebar view: a plugin asks for a new one
  // each time it runs its "open view" command.
  function _sidebarEntryOf(leaf) {
    for (const [type, entry] of _sidebarLeaves.entries()) {
      if (entry.leaves.has(leaf)) return [type, entry];
    }
    return null;
  }

  function _closeSidebarView(type, entry) {
    _sidebarLeaves.delete(type);
    const view = entry.leaf._view;
    // As above: a pending save must not run after onClose.
    const saved = view?._saveTimer ? Promise.resolve(view.save()).catch(err => console.warn('[plugins] view.save failed', err)) : null;
    const closed = view ? _closeView(view, saved) : null;
    for (const l of entry.leaves) l._view = null;
    entry.tabEl?.remove();
    entry.panelEl?.remove();
    _app()?.workspace?.trigger?.('layout-change');
    return closed;
  }

  async function _mountSidebarPluginView(leaf, viewState) {
    const type = viewState.type;
    const creator = _app()?.viewRegistry?.getViewCreator?.(type)
      || (typeof viewRegistry !== 'undefined' ? viewRegistry.get(type)?._creator : null);
    if (typeof creator !== 'function') return;

    // Already open: hand that view the state, as Obsidian does. A second view
    // in its place left the first one's timers and listeners running.
    const own = _sidebarEntryOf(leaf);
    if (own && own[0] !== type) await _closeSidebarView(...own);
    const existing = _sidebarLeaves.get(type); // after the wait: another call may have opened it
    if (existing) {
      existing.leaves.add(leaf);
      leaf._view = existing.leaf._view;
      if (viewState.active) window._setActiveLeaf(existing.leaf);
      await existing.mounted?.catch(() => {}); // the call that opened it reports that
      if (Object.keys(viewState.state || {}).length) await leaf._view?.setState?.(viewState.state, { history: false });
      return;
    }

    const side = leaf._side === 'left' ? 'left' : 'right';
    const view = creator(leaf);
    leaf._view = view;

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

    const entry = { leaf, leaves: new Set([leaf]), side, tabEl, panelEl, mounted: null };
    _sidebarLeaves.set(type, entry);
    entry.mounted = _mountItemViewIntoHost(bodyEl, view, leaf, viewState);
    _app()?.workspace?.trigger?.('layout-change');
    await entry.mounted;
  }

  window._applyPluginViewState = async function _applyPluginViewState(leaf, viewState, eState) {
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
    const file = viewState.state?.file || null;
    // Obsidian's setViewState replaces what the leaf shows, so switch the
    // active tab in place. A file other than the active one opens normally first.
    let tab = jLeaf.tabs.find(t => t.id === jLeaf.activeTabId);
    if (file && tab?.path !== file) {
      await leaf.openFile(file, { active: !!viewState.active, eState });
      tab = jLeaf.tabs.find(t => t.id === jLeaf.activeTabId);
      if (jType === 'md') return;
    }
    if (!tab) return;
    if (jType === 'base') { // Jasper's own view; the state may pick one of the file's
      const { viewName } = viewState.state || {};
      if (tab.type !== 'base' || typeof viewName !== 'string' || viewName === tab._baseView) return;
      tab._baseView = viewName;
      if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(jasperLeafId);
      return;
    }
    if (tab.dirty && tab.type === 'md' && typeof saveActiveTab === 'function') {
      await saveActiveTab(tab.id, jasperLeafId);
      if (tab.dirty) return; // save failed: keep the editor and its text
    }
    if (jType === 'md') {
      if (tab.type === 'md' || !tab.path) return;
      // The plugin view may have rewritten the file, so reload before editing.
      await _unmountRootPluginView(jasperLeafId);
      // Still unsaved: its last save failed, and tab.content is that text.
      try { if (!tab.dirty) tab.content = await api.readFile(tab.path); } catch (err) {
        console.warn('[plugins] could not reopen as markdown', err);
        return;
      }
      tab.type = 'md';
      tab._version = (tab._version || 0) + 1;
      delete tab.icon;
      delete tab.viewState;
    }
    // Same view type on the tab that already shows it: the mount keeps the
    // view, so hand it the new state, as Obsidian does. Only a state that
    // says more than "this file" is passed on, so the file is not read again.
    const kept = _mountedRootViews.get(jasperLeafId);
    const keepView = jType !== 'md' && tab.type === jType && kept?.viewType === jType && kept.tabId === tab.id;
    const nextState = viewState.state || {};
    if (jType !== 'md') {
      tab.type = jType;
      tab.icon = jType;
      tab.viewState = nextState;
      if (!tab.path) tab.title = viewState.state?.title || viewState.type;
    }
    if (typeof renderTabs === 'function') renderTabs(jasperLeafId);
    if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(jasperLeafId);
    if (typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
    const sameFileOnly = Object.keys(nextState).every(k => k === 'file')
      && (nextState.file == null || nextState.file === tab.path);
    if (keepView && _mountedRootViews.get(jasperLeafId)?.view === kept.view && !sameFileOnly
        && typeof kept.view.setState === 'function') {
      await kept.view.setState(nextState, { history: false });
    }
  };

  // Obsidian opens a note through setViewState, which plugins patch to show
  // their own view for some notes (Kanban). Unpatched, this changes nothing.
  window._offerNoteToPlugins = function _offerNoteToPlugins(leafId, path) {
    const jLeaf = state?.workspace ? findNodeById(state.workspace.root, leafId) : null;
    const tab = jLeaf?.tabs.find(t => t.id === jLeaf.activeTabId);
    if (!_app() || tab?.type !== 'md' || tab.path !== path) return;
    return _getOrCreateRootLeaf(leafId)?.setViewState({ type: 'markdown', state: { file: path } })
      ?.catch?.(err => console.warn('[plugins] view switch failed', err));
  };

  // Obsidian's leaf.detach() closes that leaf. A root WorkspaceLeaf here is a
  // Jasper pane, and the Obsidian leaf it stands for is the pane's tab: the
  // one the plugin view was mounted into, else the active one. Returns true
  // when it handled the view's teardown (WorkspaceLeaf.detach skips its own).
  window._detachPluginLeaf = function _detachPluginLeaf(leaf) {
    if (!leaf) return false;
    const side = _sidebarEntryOf(leaf);
    if (side) {
      _closeSidebarView(...side);
      return true;
    }
    const leafId = leaf._jasperLeafId;
    if (!leafId) return false;
    const mounted = _mountedRootViews.get(leafId);
    const mountedTabId = mounted && mounted.leaf === leaf ? mounted.tabId : null;
    _unmountRootPluginView(leafId);
    // A plugin's onunload commonly detaches its own leaves. During a bulk
    // unload (quit, vault switch, the enable-state reconcile that reloads
    // every plugin) the tab must stay: the view comes back when the plugin
    // reloads, and the saved layout keeps it (core/main.js _shutdownPlugins).
    if (window._pluginsShuttingDown) return true;
    const jLeaf = state?.workspace && typeof findNodeById === 'function'
      ? findNodeById(state.workspace.root, leafId)
      : null;
    if (!jLeaf || typeof closeTabInLeaf !== 'function') return true;
    const tabId = (mountedTabId && jLeaf.tabs.some(t => t.id === mountedTabId))
      ? mountedTabId
      : jLeaf.activeTabId;
    if (!tabId) return true;
    closeWhenSaved(leafId, t => t.id === tabId, () => {
      closeTabInLeaf(state.workspace, leafId, tabId);
      if (typeof _afterTreeMutation === 'function') _afterTreeMutation(leafId);
      if (typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
    });
    return true;
  };

  window._unmountPluginViewInLeaf = _unmountRootPluginView;

  // The text view (Kanban and the like) a plugin shows for this tab, or null.
  window._pluginTextView = function _pluginTextView(leafId, tab) {
    const mounted = _mountedRootViews.get(leafId);
    return mounted && mounted.tabId === tab.id && mounted.view instanceof TextFileView ? mounted.view : null;
  };

  // The file changed under a plugin's text view: hand it the tab's new text, as
  // Obsidian does. Mounting it again would reset it. False without such a view.
  window._loadIntoPluginView = function _loadIntoPluginView(leafId, tab) {
    const view = window._pluginTextView(leafId, tab);
    if (!view) return false;
    view.data = tab.content;
    try { view.setViewData(tab.content, false); } catch (err) { console.warn('[plugins] view.setViewData threw', err); }
    return true;
  };

  // Give a pane the DOM shape Obsidian plugins query: the view type on
  // `.workspace-leaf-content[data-type]` and, for a note, the source view
  // classes on the editor container (Editing Toolbar mounts its top bar into
  // `.markdown-source-view`). Called after every mount (workspace/views.js).
  window._syncLeafObsidianDom = function _syncLeafObsidianDom(leafId, tab) {
    const editorContent = typeof _leafEl === 'function' ? _leafEl(leafId, 'editor-content') : null;
    const leafContent = editorContent?.closest('.workspace-leaf-content');
    if (leafContent) leafContent.dataset.type = tab ? _toObsidianType(tab.type) : 'empty';
    if (!editorContent) return;
    const isNote = tab?.type === 'md';
    const source = isNote && typeof _tabIsSourceMode === 'function' && _tabIsSourceMode(tab);
    editorContent.classList.toggle('markdown-source-view', isNote);
    editorContent.classList.toggle('mod-cm6', isNote);
    editorContent.classList.toggle('is-live-preview', isNote && !source);
  };

  // Register a plugin viewCreator into Jasper's dynamic view_registry.js so
  // main-pane tabs with `tab.type === type` mount the plugin's ItemView.
  // Not window.registerView: view_registry.js loads later and declares a global
  // of that name, which replaced this one and left plugin views blank.
  window._registerPluginView = function _registerPluginView(type, viewCreator) {
    if (!type || typeof viewCreator !== 'function') return;
    if (typeof viewRegistry === 'undefined') return;
    viewRegistry.set(type, {
      _isPluginView: true,
      _creator: viewCreator,
      icon: null,
      mount(leafId, tab) {
        const editorContent = typeof _leafEl === 'function' ? _leafEl(leafId, 'editor-content') : null;
        const viewPlugin = typeof _leafEl === 'function' ? _leafEl(leafId, 'view-plugin') : null;
        const titleEl = typeof _leafEl === 'function' ? _leafEl(leafId, 'active-file-title') : null;
        // Re-rendering the tab that already shows this view keeps the view, as
        // Obsidian keeps a leaf's view when its type does not change. A new
        // view here unloaded the old one with its file read still pending
        // (one board open mounted Kanban twice).
        const current = _mountedRootViews.get(leafId);
        if (current && current.viewType === type && current.tabId === tab.id && current.creator === viewCreator
            && viewPlugin && current.view.containerEl?.parentElement === viewPlugin) {
          editorContent?.classList.add('hidden');
          viewPlugin.classList.remove('hidden');
          return;
        }
        _unmountRootPluginView(leafId);
        editorContent?.classList.add('hidden');
        if (typeof unmountEditor === 'function') unmountEditor(leafId);
        if (typeof _teardownGraph === 'function') _teardownGraph(leafId);
        if (typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
        if (!viewPlugin) return;
        viewPlugin.classList.remove('hidden');

        const leaf = _getOrCreateRootLeaf(leafId);
        const view = viewCreator(leaf);
        view._hostTabId = tab.id;
        leaf._view = view;
        _mountedRootViews.set(leafId, { viewType: type, view, leaf, tabId: tab.id, creator: viewCreator });
        const displayTitle = view.getDisplayText?.() || tab.title || type;
        if (titleEl) titleEl.textContent = displayTitle;
        if (tab.title !== displayTitle) {
          tab.title = displayTitle;
          if (typeof renderTabs === 'function') renderTabs(leafId);
        }
        // tab.path survives restarts (viewState does not), so it is what brings
        // a file-backed view back.
        const viewStateOut = { ...(tab.viewState || {}) };
        if (tab.path) viewStateOut.file = tab.path;
        _mountItemViewIntoHost(viewPlugin, view, leaf, { type, state: viewStateOut });
      },
      unmount(leafId) {
        _unmountRootPluginView(leafId);
      },
    });
    // Workspace restore runs before plugins load: mount the tabs that were
    // waiting for this view type.
    for (const leafId of (typeof getAllLeafIds === 'function' && state?.workspace?.root ? getAllLeafIds(state.workspace.root) : [])) {
      const jLeaf = findNodeById(state.workspace.root, leafId);
      const active = jLeaf?.tabs.find(t => t.id === jLeaf.activeTabId);
      if (active?.type === type && typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(leafId);
    }
  };

  window._unregisterPluginView = function _unregisterPluginView(type) {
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
    return _heldFile(a.vault, tab.path);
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
    if (target === 'file-explorer') return [window._fileExplorerLeaf?.(_app())].filter(Boolean);
    const out = [];
    for (const leaf of _allLeaves()) {
      const t = leaf.getViewState().type;
      if (t === target || _toObsidianType(t) === target) {
        out.push(leaf);
      }
    }
    return out;
  };

  // `direction` is Obsidian's, which names the divider: 'vertical' (its
  // default) opens the new pane to the right, 'horizontal' below. Jasper's tree
  // names the axis the panes are laid out on, so the two words swap.
  window._splitRootLeaf = function (leafId, direction, before) {
    if (!leafId || typeof splitLeaf !== 'function' || !state?.workspace) return null;
    const newId = splitLeaf(state.workspace, leafId, direction === 'horizontal' ? 'vertical' : 'horizontal');
    if (!newId) return null;
    if (before) {
      const path = findPath(state.workspace.root, newId);
      const { parent, index } = path[path.length - 1];
      parent.children.splice(index - 1, 2, parent.children[index], parent.children[index - 1]);
    }
    if (typeof renderWorkspaceTree === 'function') renderWorkspaceTree();
    return _getOrCreateRootLeaf(newId);
  };

  window._getLeaf = function (newLeaf, direction) {
    const active = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    if (!active) return _allRootLeaves()[0] || null;
    if (newLeaf === 'split') {
      const leaf = window._splitRootLeaf(active.id, direction);
      if (leaf) return leaf;
    }
    // 'window' too: plugins cannot open a Jasper pop-out, and the current pane
    // (the fallback below) would lose the note it shows.
    if (newLeaf === true || newLeaf === 'tab' || newLeaf === 'window') {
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
    if (!leaf || window._revealFileExplorer?.(leaf)) return;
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

  // A link to a note that does not exist creates it, as Obsidian does.
  async function _createLinkedNote(app, linkpath, sourcePath) {
    // An image or canvas made out of nothing would be a broken file.
    if (_isUriLike(linkpath) || _attachmentKind(linkpath) !== null || /\.(canvas|base)$/i.test(linkpath)) return null;
    let path = _normVaultRel(linkpath);
    if (!path) return null;
    if (!/\.md$/i.test(path)) path += '.md';
    // A name the link resolver reads differently ("cube^3") may be there already.
    const there = app.vault.getFileByPath(path);
    if (there) return there;
    const slash = path.lastIndexOf('/');
    if (slash === -1) {
      const parent = app.fileManager.getNewFileParent(sourcePath, path)?.path || '';
      if (parent && parent !== '/') path = `${parent}/${path}`;
    } else if (!app.vault.getFolderByPath(path.slice(0, slash))) {
      await app.vault.createFolder(path.slice(0, slash));
    }
    return app.vault.create(path, '');
  }

  // The file first, the pane after: a link that leads nowhere must not leave an
  // empty tab behind.
  window._openLinkText = async function (linktext, sourcePath, newLeaf, openViewState) {
    const a = _app();
    if (!a) return;
    const link = parseLinktext(String(linktext ?? '').split('|')[0].trim());
    const from = sourcePath || '';
    let dest;
    if (link.path) {
      dest = a.metadataCache.getFirstLinkpathDest(link.path, from) || await _createLinkedNote(a, link.path, from);
    } else if (link.subpath) { // [[#Heading]]: the note the link is in
      dest = (from && a.vault.getFileByPath(from)) || window._getActiveFile(a);
    }
    if (!dest) return;
    const eState = { ...(link.subpath ? { subpath: link.subpath } : {}), ...(openViewState?.eState || {}) };
    await window._getLeaf(newLeaf)?.openFile(dest, { ...openViewState, eState });
  };

  // Emit `active-leaf-change` and `file-open` when the focused leaf or active
  // file changes. Called on tab switch, file open, tab close, and after boot.
  // In Obsidian every tab is a leaf, so switching tabs inside one pane is an
  // active-leaf change too (Editing Toolbar mounts its top bar on it), and a
  // reading/editing switch is a layout change.
  window._emitWorkspaceActiveChange = function _emitWorkspaceActiveChange(force) {
    const ws = _app()?.workspace;
    if (!ws) return;
    const active = typeof _activeLeaf === 'function' ? _activeLeaf() : null;
    const tab = active ? active.tabs.find(t => t.id === active.activeTabId) : null;
    const leafId = active?.id || null;
    const tabId = tab?.id || null;
    const mode = tab ? (tab.readingView ? 'preview' : 'source') : null;
    const filePath = tab?.path || null;

    const leafChanged = force || leafId !== _lastActiveLeafId || tabId !== _lastActiveTabId;
    if (leafChanged) {
      _lastActiveLeafId = leafId;
      _lastActiveTabId = tabId;
      _lastActiveMode = mode;
      const wsLeaf = leafId ? _getOrCreateRootLeaf(leafId) : null;
      ws.trigger('active-leaf-change', wsLeaf);
    } else if (mode !== _lastActiveMode) {
      _lastActiveMode = mode;
      ws.trigger('layout-change');
    }
    if (force || filePath !== _lastActiveFilePath) {
      _lastActiveFilePath = filePath;
      const file = filePath && _app()?.vault ? _heldFile(_app().vault, filePath) : null;
      ws.trigger('file-open', file);
    }
  };
})();
