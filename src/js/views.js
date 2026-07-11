/* ═══════════════════════════════════════════════════════
   JASPER UI — views.js
   File tree, tabs, editor area rendering, sidebar toggle,
   word/char count.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Workspace tree accessors ─────────────────────────────
// Thin bindings of workspace.js's pure tree functions to the global `state`,
// so call sites read `_activeLeaf()`/`_activeTab()` instead of threading
// `state.workspace` through every function. "Active" means the pane that last
// had focus (state.workspace.activeLeafId) — the one global commands/hotkeys
// (⌘B, toggle-reading-view, ...) and the singular status-bar items operate on.
function _activeLeaf() {
  return getActiveLeaf(state.workspace);
}
function _activeTab() {
  const leaf = _activeLeaf();
  return leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
}


// Find the DOM element with `data-role="role"` inside the given leaf's
// rendered subtree. Every leaf clones the same #workspace-leaf-template, so
// its internal roles (tab-bar, editor-content, editor-body, ...) are never
// globally-unique ids — they must be looked up scoped to one leaf's DOM.
function _leafEl(leafId, role) {
  const leafNode = document.querySelector(`.workspace-leaf[data-leaf-id="${CSS.escape(String(leafId))}"]`);
  return leafNode ? leafNode.querySelector(`[data-role="${role}"]`) : null;
}

// Resolve the tab-bar element that should host `leafId`'s tabs. When the
// workspace is unsplit (root is a single leaf) the root leaf's tabs render into
// the window-level #header-tabs strip (Obsidian-style); every other case (split
// panes, headless fixtures without #header-tabs) falls back to the leaf-scoped
// strip. body.layout-unsplit hides whichever strip isn't in use.
function _tabBarEl(leafId) {
  const ws = state.workspace;
  if (ws && ws.root && ws.root.kind === 'leaf' && ws.root.id === leafId) {
    const hb = document.querySelector('#header-tabs [data-role="tab-bar"]');
    if (hb) return hb;
  }
  return _leafEl(leafId, 'tab-bar');
}

// ── Workspace tree DOM render (EH-0013) ──────────────────
// Recursively builds the split-tree DOM into #workspace-root-mount from
// state.workspace, cloning #workspace-leaf-template per leaf. This is a FULL
// rebuild — call only on tree-SHAPE changes (split, close, hot-reload), never
// on tab-switch or keystroke: it tears down and reclones every leaf's DOM,
// which would kill any mounted CM6 instance inside it. renderTabs() and
// renderEditorForActiveTab() handle the finer-grained per-leaf updates.
// No-op outside a real DOM (headless unit-test fixtures that build their own
// minimal stub markup instead of loading index.html).
function renderWorkspaceTree() {
  const mount = $('workspace-root-mount');
  if (!mount) return;
  mount.innerHTML = '';
  mount.appendChild(_buildWorkspaceNode(state.workspace.root));
  // Drive the header-vs-pane tab-strip visibility (see #header-tabs CSS).
  const unsplit = state.workspace.root.kind === 'leaf';
  document.body.classList.toggle('layout-unsplit', unsplit);
  // When split, nothing renders into #header-tabs — clear any tabs it held from
  // a prior unsplit render so they don't linger (hidden) in the DOM.
  if (!unsplit) {
    const hb = document.querySelector('#header-tabs [data-role="tab-bar"]');
    if (hb) hb.querySelectorAll('.tab').forEach(t => t.remove());
  }
  // Populate every pane's tab strip + content immediately — essential right
  // after a split, whose new leaf otherwise shows only the inert template.
  getAllLeafIds(state.workspace.root).forEach(leafId => {
    renderTabs(leafId);
    renderEditorForActiveTab(leafId);
  });
}

// After a mutation that MIGHT have closed/replaced a leaf (closeTabInLeaf,
// closeLeaf), pick the cheapest correct re-render: if `leafId` still exists,
// only its own tabs/content changed — a targeted re-render suffices. If it's
// gone (closeLeaf collapsed/removed/replaced it), the tree's *shape* changed
// and the DOM must be fully rebuilt — and the old leaf's CM6 instance (if
// any) must be torn down here, since nothing else prunes editorHandles for a
// leaf id no longer present in the tree.
function _afterTreeMutation(leafId) {
  if (findNodeById(state.workspace.root, leafId)) {
    renderTabs(leafId);
    renderEditorForActiveTab(leafId);
  } else {
    unmountEditor(leafId);
    disposeGraphLeaf(leafId); // drop any graph state for the vanished leaf
    disposeCanvasLeaf(leafId); // drop any canvas state for the vanished leaf
    renderWorkspaceTree();
  }
}

function _buildWorkspaceNode(node) {
  if (node.kind === 'split') {
    const el = document.createElement('div');
    el.className = `workspace-split mod-${node.direction}`;
    el.dataset.splitId = node.id;
    node.children.forEach((child, i) => {
      if (i > 0) {
        const handle = document.createElement('div');
        handle.className = 'workspace-split-handle';
        handle.dataset.splitId = node.id;
        handle.dataset.index = String(i - 1);
        el.appendChild(handle);
      }
      const childEl = _buildWorkspaceNode(child);
      childEl.style.flexBasis = node.sizes[i] + '%';
      el.appendChild(childEl);
    });
    return el;
  }
  return _buildLeafNode(node);
}

function _buildLeafNode(node) {
  const el = document.createElement('div');
  el.className = 'workspace-leaf';
  el.dataset.leafId = node.id;
  const template = $('workspace-leaf-template');
  if (template && template.content) {
    el.appendChild(template.content.cloneNode(true));
  }
  return el;
}

// Every tab across every leaf in the workspace tree (used by settings that
// apply globally, e.g. toggleVimMode, rather than to just the active pane).
function _allTabs() {
  return getAllLeafIds(state.workspace.root)
    .map(id => findNodeById(state.workspace.root, id))
    .flatMap(leaf => leaf.tabs);
}

// Close the active tab (EH-0016 ⌘W). Delegates to workspace.js's
// closeTabInLeaf, which falls back to the last remaining tab in the leaf, or
// (via closeLeaf) a fresh empty tab if that was the leaf's last one — a leaf
// is never left with zero tabs. No-op if there are no tabs (defensive — the
// hotkey can fire from any focus).
function closeActiveTab() {
  const leaf = _activeLeaf();
  if (!leaf.tabs.length) return;
  const closedLeafId = leaf.id;
  closeTabInLeaf(state.workspace, closedLeafId, leaf.activeTabId);
  // If closing the tab emptied the leaf, closeTabInLeaf/closeLeaf replaces it
  // with a fresh leaf (new id) — clean up the old leaf's orphaned CM6 instance
  // so it doesn't leak.
  if (!findNodeById(state.workspace.root, closedLeafId)) {
    unmountEditor(closedLeafId);
    disposeGraphLeaf(closedLeafId); // drop any graph state for the replaced leaf
    disposeCanvasLeaf(closedLeafId); // drop any canvas state for the replaced leaf
  }
  _afterTreeMutation(closedLeafId);
  requestSaveWorkspace();
}

// Pop `leafId`'s pane out into its own OS-level window (EH-0004, dependent on
// EH-0001's schema + EH-0002's spawn command). Extracts the leaf's own
// subtree (a leaf is never split, so the subtree is just the leaf node
// itself), asks the backend to spawn a window for it, and ONLY on confirmed
// spawn prunes the leaf out of this window's tree the same way closeLeaf does
// (collapsing/removing empty splits, falling back to a fresh empty leaf if it
// was the last pane) and records the new floating window in
// state.workspace.floatingWindows so it persists across restarts. Spawn must be
// awaited before any local teardown: a failed spawn must leave the pane exactly
// as it was (no orphaned window, no phantom persisted entry re-spawned every
// boot). No-op if leafId doesn't resolve to a real leaf (defensive — same guard
// style as closeTabInLeaf/closeOtherTabs).
async function popOutLeaf(leafId) {
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf || leaf.kind !== 'leaf') return;

  // Cascade each successive pop-out's default position so repeated pop-outs
  // don't spawn exactly on top of one another; the user can still drag/resize.
  const n = state.workspace.floatingWindows.length;
  const bounds = { x: 80 + n * 24, y: 80 + n * 24, width: 640, height: 480, maximized: false };
  // Detached clone taken BEFORE closeLeaf mutates the live `leaf` — this is the
  // subtree both the backend and the persisted floatingWindows entry get.
  const snapshot = _serializeNode(leaf);

  try {
    await api.openFloatingLeaf(snapshot, bounds);
  } catch (err) {
    showToast(`Pop-out failed: ${err.message || err.code}`);
    return; // leaf stays put, nothing torn down, nothing persisted
  }

  // Spawn confirmed — now safe to tear down this window's live view state
  // (mirrors closeActiveTab's cleanup so no CM6/graph handle leaks), prune the
  // leaf, and persist the new floating window.
  unmountEditor(leafId);
  disposeGraphLeaf(leafId);
  disposeCanvasLeaf(leafId);
  closeLeaf(state.workspace, leafId);
  state.workspace.floatingWindows.push(Object.assign({ tree: snapshot }, bounds));
  _afterTreeMutation(leafId);
  requestSaveWorkspace();
}

// ── Left panel toggle ────────────────────────────────────
function setLeftPanel(open, opts) {
  opts = opts || {};
  state.leftPanelOpen = open;
  const leftPanel = $('left-panel');
  if (leftPanel) {
    leftPanel.classList.toggle('collapsed', !open);
    leftPanel.setAttribute('aria-hidden', (!open).toString());
  }
  const collapseBtn = $('ribbon-collapse-btn');
  if (collapseBtn) collapseBtn.classList.toggle('sidebar-closed', !open);
  // Mirror into the persisted workspace document (EH-0013) so the sidebar
  // state survives a restart. `opts.silent` skips the save trigger — used
  // when applying a just-loaded state, not a fresh user change.
  if (state.workspace) {
    state.workspace.leftSidebar = { collapsed: !open };
    if (!opts.silent) requestSaveWorkspace();
  }
}

// ── Right panel toggle (EH-0013 §6 right-sidedock) ──────
// Mirrors setLeftPanel one-for-one: toggles the .collapsed class on
// #right-panel, mirrors into state.workspace.rightSidebar, debounced save
// unless `opts.silent`. Kept as a sibling rather than parameterizing
// setLeftPanel — the left version has 6 existing call sites (actions.js,
// main.js) and a ribbon-button side-effect (#ribbon-collapse-btn dimming)
// the right side doesn't share, so parameterizing would churn those sites
// for no readability gain.
function setRightPanel(open, opts) {
  opts = opts || {};
  state.rightPanelOpen = open;
  const rightPanel = $('right-panel');
  if (rightPanel) {
    rightPanel.classList.toggle('collapsed', !open);
    rightPanel.setAttribute('aria-hidden', (!open).toString());
  }
  if (state.workspace) {
    state.workspace.rightSidebar = { collapsed: !open };
    if (!opts.silent) requestSaveWorkspace();
  }
}

// ── Right-panel tab switching ────────────────────────────
// Mirrors the left panel's toggle-panel pattern: clicking a
// .right-panel-tab shows its matching #panel-<name> and activates
// that tab, hiding the others.

function switchRightPanelView(viewName) {
  // Update tab active states
  for (const tab of document.querySelectorAll('.right-panel-tab')) {
    const target = tab.dataset.rightPanel;
    tab.classList.toggle('active', target === viewName);
  }
  // Show/hide panel views
  for (const pv of document.querySelectorAll('#right-panel .panel-view')) {
    const match = pv.id.replace('panel-', '');
    pv.classList.toggle('active', match === viewName);
  }
}

// ── Advanced Tables panel toggle ─────────────────────────
// Opens the right sidebar and switches it to the Advanced Tables view.
// If the right sidebar is already open on Advanced Tables, closes it.
// If open on a different view, switches to Advanced Tables.

function toggleAdvancedTablesPanel() {
  const rightPanel = $('right-panel');
  if (!rightPanel) return;

  const isCollapsed = rightPanel.classList.contains('collapsed');
  const advancedTab = document.querySelector('[data-right-panel="advanced-tables"]');
  const isAdvancedActive = advancedTab && advancedTab.classList.contains('active');

  if (!isCollapsed && isAdvancedActive) {
    // Already showing Advanced Tables — close the sidebar
    setRightPanel(false);
  } else {
    // Open sidebar + switch to Advanced Tables view
    if (isCollapsed) setRightPanel(true);
    switchRightPanelView('advanced-tables');
  }
}

// ── Render editor area for a leaf's active tab ───────────
// Defaults to the focused leaf when called with no argument (existing call
// sites throughout the app); renderWorkspaceTree() calls this once per leaf
// explicitly so a freshly-split pane's content is mounted immediately.
function renderEditorForActiveTab(leafId) {
  leafId = leafId || _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (!leaf || !tab) return;

  const editorContent = _leafEl(leafId, 'editor-content');
  const viewGraph     = _leafEl(leafId, 'view-graph');
  const viewCanvas    = _leafEl(leafId, 'view-canvas');
  const viewBase      = _leafEl(leafId, 'view-base');

  // Hide all special views first; whichever registered view owns this tab's
  // type re-shows its own region from inside mount() below.
  editorContent?.classList.remove('hidden');
  viewGraph?.classList.add('hidden');
  viewCanvas?.classList.add('hidden');
  viewBase?.classList.add('hidden');

  // The empty-tab action menu belongs only to the 'empty' view; clear it here
  // so every other view starts clean (the 'empty' mount re-adds it).
  if (editorContent) {
    editorContent.classList.remove('has-empty-menu');
    editorContent.querySelector('.empty-tab-menu')?.remove();
  }

  // Registry dispatch (EH-0003): every built-in tab.type ('md'/'empty'/
  // 'graph'/'canvas') is registered below via registerView(). An
  // unregistered type is a programming error, not a state to paper over —
  // getView() returning null here means nothing mounts for this tab.
  const view = getView(tab.type);
  if (view && typeof view.mount === 'function') {
    view.mount(leafId, tab);
  }
}

// Shared tail for the 'md' and 'empty' view mounts (EH-0003): refresh this
// leaf's own properties panel and, if this leaf is the focused pane, the
// singular backlink count + backlinks list (no-op for non-vault tabs); then
// cancel any graph rAF loop and interaction listeners left over from a
// previous graph tab in this leaf.
function _finishTextViewMount(leafId, isFocused) {
  if (isFocused) {
    updateBacklinkCount();
    renderBacklinksPanel();
  }
  renderPropertiesPanel(leafId);
  _teardownGraph(leafId);
  disposeCanvasLeaf(leafId);
}

// ── Tab rendering ────────────────────────────────────────
const TAB_ICONS = {
  graph:  `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><circle cx="12" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/><line x1="12" y1="7" x2="5" y2="17"/><line x1="12" y1="7" x2="19" y2="17"/></svg>`,
  canvas: `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`,
  md:     `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`,
  base:   `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><rect x="3" y="3" width="18" height="18" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/><line x1="3" y1="15" x2="21" y2="15"/><line x1="9" y1="9" x2="9" y2="21"/></svg>`,
};

// ── Built-in view registrations (EH-0003) ────────────────
// Registers the pre-existing graph/canvas/md/empty behaviors through the
// registry defined in view_registry.js, so renderEditorForActiveTab()'s
// dispatch above has a real table to look up instead of falling through to
// nothing. Pure move of the old if/else bodies — no behavior change.
registerView('graph', {
  mount(leafId, tab) {
    const viewGraph     = _leafEl(leafId, 'view-graph');
    const editorContent = _leafEl(leafId, 'editor-content');
    const titleEl       = _leafEl(leafId, 'active-file-title');
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // graph view owns the area
    viewGraph?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = 'Graph view';
    // Leaving a canvas tab in this leaf: drop its interaction listeners +
    // per-leaf state (mirrors the _teardownGraph call the canvas view makes
    // in the opposite direction below).
    disposeCanvasLeaf(leafId);
    // Start graph animation. leafId is threaded so drawGraph resolves THIS
    // leaf's canvas via _leafEl (the template's data-role, not a global id).
    setTimeout(() => drawGraph(leafId), 50);
  },
  icon: TAB_ICONS.graph,
});

registerView('canvas', {
  mount(leafId, tab) {
    const viewCanvas    = _leafEl(leafId, 'view-canvas');
    const editorContent = _leafEl(leafId, 'editor-content');
    const titleEl       = _leafEl(leafId, 'active-file-title');
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // canvas view owns the area
    viewCanvas?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = tab.title;
    // Leaving the graph tab: cancel the rAF loop AND abort the interaction
    // listeners (one call drops every handler drawGraph attached).
    _teardownGraph(leafId);
    _loadCanvasTab(leafId, tab);
  },
  icon: TAB_ICONS.canvas,
});

// Parses `tab`'s file content (reading it first via api.readFile if not yet
// cached on the tab — mirrors openFileInEditor's load-then-render pattern for
// 'md' tabs, split out here since canvas tabs skip that path entirely, see
// openFileInEditor) into a JSONCanvas model (canvas.js's parseCanvasFile) and
// mounts it onto this leaf's <canvas data-role="canvas-scene"> via
// mountCanvasScene. An empty file (a brand-new canvas from the 'create-canvas'
// ribbon action, which writes '') or a parse failure both fall back to the
// canvas-empty placeholder rather than a blank scene; a parse failure on
// non-empty content additionally toasts, since that's a real problem (bad
// JSON) rather than "nothing here yet".
function _loadCanvasTab(leafId, tab) {
  const render = () => {
    // Re-resolve the leaf/active tab: the async api.readFile below can
    // resolve after the user switched tabs/leaves or closed this one.
    const leaf = findNodeById(state.workspace.root, leafId);
    const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    if (!activeTab || activeTab.id !== tab.id || activeTab.type !== 'canvas') return;

    const canvasEl    = _leafEl(leafId, 'canvas-scene');
    const canvasEmpty = _leafEl(leafId, 'canvas-empty');
    const container   = _leafEl(leafId, 'view-canvas');

    let model = { nodes: [], edges: [] };
    const text = tab.content || '';
    if (text.trim().length > 0) {
      try {
        model = parseCanvasFile(text);
      } catch (err) {
        showToast(`Canvas parse failed: ${err.message}`);
      }
    }

    const empty = model.nodes.length === 0;
    canvasEmpty?.classList.toggle('hidden', !empty);
    canvasEl?.classList.toggle('hidden', empty);
    if (!empty) mountCanvasScene(leafId, canvasEl, container, model);
  };

  if (tab.content != null) { render(); return; }
  if (!tab.path) { render(); return; }
  api.readFile(tab.path)
    .then(text => { tab.content = text; render(); })
    .catch(err => { tab.content = ''; showToast(`Open failed: ${err.message || err.code}`); render(); });
}

registerView('base', {
  mount(leafId, tab) {
    const viewBase       = _leafEl(leafId, 'view-base');
    const editorContent  = _leafEl(leafId, 'editor-content');
    const titleEl        = _leafEl(leafId, 'active-file-title');
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // base view owns the area
    viewBase?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = tab.title;
    // Leaving a graph/canvas tab in this leaf: drop their per-leaf state
    // (mirrors the teardown calls the other special views make).
    _teardownGraph(leafId);
    disposeCanvasLeaf(leafId);
    _loadBaseTab(leafId, tab);
  },
  icon: TAB_ICONS.base,
});

// Obsidian-style action menu shown in an empty ("New tab") pane. Buttons carry
// data-action so the global delegated handler (events.js) dispatches them; the
// shortcut hints are display-only and adapt ⌘/Ctrl to the platform.
function _emptyTabMenuHTML() {
  const mac = document.body.classList.contains('platform-mac');
  const chord = (key) => mac ? '⌘' + key : 'Ctrl+' + key;
  const rows = [
    { action: 'create-new-note',     label: I18n.t('empty_tab.create_note'), sc: chord('N') },
    { action: 'open-quick-switcher', label: I18n.t('empty_tab.go_to_file'),  sc: chord('O') },
    { action: 'close-tab',           label: I18n.t('empty_tab.close'),       sc: '' },
  ];
  return rows.map(r =>
    `<button class="empty-tab-action" data-action="${r.action}">${_escapeHtml(r.label)}` +
    `${r.sc ? ` <span class="empty-tab-shortcut">(${r.sc})</span>` : ''}</button>`
  ).join('');
}

registerView('empty', {
  mount(leafId, tab) {
    const titleEl       = _leafEl(leafId, 'active-file-title');
    const inlineTitleEl = _leafEl(leafId, 'inline-title');
    // The footer status bar (word/char/backlink counts) is a single global
    // instance bound to whichever pane last had focus.
    const isFocused = leafId === state.workspace.activeLeafId;
    if (titleEl) titleEl.textContent = I18n.t('tabs.new_tab');
    if (inlineTitleEl) inlineTitleEl.textContent = '';
    _exitReadingView(leafId);
    unmountEditor(leafId);
    // Render the centered action menu (Create note / Go to file / Close). The
    // renderEditorForActiveTab prologue removed any prior menu; re-add here.
    const editorContent = _leafEl(leafId, 'editor-content');
    if (editorContent) {
      editorContent.classList.add('has-empty-menu');
      let menu = editorContent.querySelector('.empty-tab-menu');
      if (!menu) {
        menu = document.createElement('div');
        menu.className = 'empty-tab-menu';
        editorContent.appendChild(menu);
      }
      menu.innerHTML = _emptyTabMenuHTML();
    }
    _finishTextViewMount(leafId, isFocused);
  },
  icon: TAB_ICONS.md,
});

registerView('md', {
  mount(leafId, tab) {
    const titleEl       = _leafEl(leafId, 'active-file-title');
    const inlineTitleEl = _leafEl(leafId, 'inline-title');
    const isFocused = leafId === state.workspace.activeLeafId;
    let displayTitle = tab.title;
    if (tab.title === 'New tab') {
      displayTitle = I18n.t('tabs.new_tab');
    } else if (tab.title === 'Welcome') {
      displayTitle = I18n.t('tabs.welcome');
    }
    if (titleEl) titleEl.textContent = displayTitle + (tab.dirty ? ' •' : '');
    if (inlineTitleEl) inlineTitleEl.textContent = displayTitle;
    if (tab.readingView && tab.path != null) {
      _showReadingView(tab, leafId);
    } else {
      _exitReadingView(leafId);
      // Vault-backed tab: mount the CM6 editor with the tab's markdown.
      // Pathless tabs (e.g. Welcome) keep their seeded HTML untouched.
      if (tab.path != null) {
        const handle = mountEditor(leafId, tab.content || '');
        // Apply per-tab vim setting if present.
        if (handle && tab.vim != null) {
          handle.reconfigure({ vim: tab.vim });
        }
        if (isFocused) updateWordCount();
      } else {
        // Pathless tab has no CM6 editor; clear any stale handle.
        unmountEditor(leafId);
      }
    }
    _finishTextViewMount(leafId, isFocused);
  },
  icon: TAB_ICONS.md,
});

// Renders `leafId`'s (default: the focused leaf's) own tab strip from its own
// tabs — each leaf's .tab-bar is scoped to that leaf, so re-rendering one
// leaf's tabs must never touch another leaf's tab-bar.
function renderTabs(leafId) {
  leafId = leafId || _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf) return;
  const bar = _tabBarEl(leafId);
  if (!bar) return;
  bar.querySelectorAll('.tab').forEach(t => t.remove());
  const newTabBtn = bar.querySelector('.tab-new');

  leaf.tabs.forEach(tab => {
    const isActive = tab.id === leaf.activeTabId;
    const el = document.createElement('div');
    el.className = 'tab' + (isActive ? ' tab-active' : '');
    el.dataset.tab = tab.id;
    el.draggable = true;
    el.setAttribute('role', 'tab');
    el.setAttribute('tabindex', '0');
    el.setAttribute('aria-selected', isActive ? 'true' : 'false');
    
    let displayTitle = tab.title;
    if (tab.title === 'New tab') {
      displayTitle = I18n.t('tabs.new_tab');
    } else if (tab.title === 'Welcome') {
      displayTitle = I18n.t('tabs.welcome');
    }
    
    // Registry dispatch (EH-0003): a registered view type's own icon wins;
    // tab.icon happens to equal tab.type for today's built-ins (graph/canvas
    // tabs set icon: 'graph'/'canvas'), so this fallback chain is unchanged
    // for them until they're moved into registered entries.
    const registeredView = getView(tab.type);
    const icon = (registeredView && registeredView.icon) || TAB_ICONS[tab.icon] || TAB_ICONS.md;
    el.innerHTML = `
      ${icon}<span class="tab-title">${_escapeHtml(displayTitle)}${tab.dirty ? ' •' : ''}</span>
      ${isActive ? `<button class="tab-close" title="${I18n.t("commands.close-tab")}" data-i18n-title="commands.close-tab" data-i18n-aria-label="commands.close-tab">×</button>` : ''}
    `;
    bar.insertBefore(el, newTabBtn);
  });
}

// ── Open file in editor ──────────────────────────────────
// Accepts a bare title (pathless/in-memory tab) or (title, vaultRelPath) for a
// real file. Real-file tabs are keyed by `path` so the same file reuses its
// tab; their on-disk text is loaded async via api.readFile and cached on the
// tab as raw markdown (EH-0006).
// `lineNo` (1-based) is optional; when provided the editor scrolls to that line
// after the content is rendered — used by search-result clicks (EH-0010).
// `opts.splitDirection` ('horizontal'|'vertical') opens the file in a fresh
// pane split off the active leaf (EH-0013 "Open to the right"/"Split down"
// context-menu entries); `opts.newTab` forces a new tab in the active leaf
// even if the file is already open there ("Open in new tab"). The
// existing-tab dedup below is scoped to whichever single leaf this call
// targets — never a workspace-wide search — so the same file can be open in
// two panes at once, which is the entire point of "open to the right".
function openFileInEditor(name, path, lineNo, opts) {
  opts = opts || {};
  let leaf = _activeLeaf();
  if (opts.splitDirection) {
    const newLeafId = splitLeaf(state.workspace, leaf.id, opts.splitDirection);
    leaf = findNodeById(state.workspace.root, newLeafId);
    leaf.tabs = []; // drop splitLeaf's auto-created empty tab; opening the real file below
    renderWorkspaceTree();
  }
  // A vault-backed .canvas file opens as a 'canvas' tab (JSONCanvas view),
  // not 'md' — its content is JSON, not prose to edit in CM6. Likewise a
  // .base file opens as a 'base' tab (query_base-backed table view, EH-0008)
  // rather than raw YAML in CM6.
  const isCanvas = typeof path === 'string' && path.endsWith('.canvas');
  const isBase = typeof path === 'string' && path.endsWith('.base');

  // 'graph' tabs are excluded from path/title matching (they carry no
  // `path`, so they'd only ever match by title, which risks a false
  // positive against a same-named note); 'canvas'/'base' tabs match by path
  // like 'md' tabs do, so reopening the same file reuses its tab instead of
  // piling up duplicates.
  const existingTab = opts.newTab ? null : leaf.tabs.find(t =>
    t.type !== 'graph' &&
    (path ? t.path === path : t.title === name));
  if (existingTab) {
    leaf.activeTabId = existingTab.id;
    renderTabs(leaf.id);
    renderEditorForActiveTab(leaf.id);
    if (lineNo && lineNo > 0) _scrollEditorToLine(lineNo, leaf.id);
    updateBacklinkCount();
    renderBacklinksPanel();
    renderPropertiesPanel(leaf.id);
    requestSaveWorkspace();
    return;
  }

  const id = _nextWorkspaceId('tab');
  const tab = isCanvas
    ? { id, title: name, type: 'canvas', icon: 'canvas', path: path || null, dirty: false, content: null }
    : isBase
      ? { id, title: name, type: 'base', icon: 'base', path: path || null, dirty: false, content: null }
      : { id, title: name, type: 'md', path: path || null, dirty: false, content: '' };
  leaf.tabs.push(tab);
  leaf.activeTabId = id;
  renderTabs(leaf.id);
  renderEditorForActiveTab(leaf.id);
  requestSaveWorkspace();

  // Load real contents for vault-backed tabs. Canvas tabs load + parse their
  // own content inside registerView('canvas').mount (_loadCanvasTab), fired
  // by renderEditorForActiveTab above — reading it again here would race a
  // second api.readFile against that one for no reason. Base tabs likewise
  // query their own rows inside registerView('base').mount (_loadBaseTab),
  // which calls query_base directly rather than reading raw file text.
  if (path) {
    if (!isCanvas && !isBase) {
      api.readFile(path)
        .then(text => {
          tab.content = text;
          if (leaf.activeTabId === tab.id) {
            renderEditorForActiveTab(leaf.id);
            if (lineNo && lineNo > 0) _scrollEditorToLine(lineNo, leaf.id);
          }
        })
        .catch(err => showToast(`Open failed: ${err.message || err.code}`));
    }

    // Refresh the backlink count + backlinks list for the newly-active file (EH-0019).
    updateBacklinkCount();
    renderBacklinksPanel();
    renderPropertiesPanel(leaf.id);
  }
}
