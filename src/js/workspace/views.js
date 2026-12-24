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
  // Per-leaf isolation: a view that throws while restoring (corrupt canvas,
  // a missing plugin view type) must not blank the other panes or abort boot.
  getAllLeafIds(state.workspace.root).forEach(leafId => {
    try {
      renderTabs(leafId);
      renderEditorForActiveTab(leafId);
    } catch (err) {
      try { console.error('[workspace] leaf failed to render', leafId, err); } catch (_) {}
      if (typeof showToast === 'function') showToast(I18n.t('workspace.leaf_render_failed'));
    }
  });
  window.__pluginApp?.workspace?.trigger?.('layout-change');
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
    if (typeof disposeWebViewerLeaf === 'function') disposeWebViewerLeaf(leafId);
    if (typeof window._unmountPluginViewInLeaf === 'function') window._unmountPluginViewInLeaf(leafId);
    renderWorkspaceTree();
  }
  window.__pluginApp?.workspace?.trigger?.('layout-change');
}

function _buildWorkspaceNode(node) {
  if (node.kind === 'split') {
    const el = document.createElement('div');
    el.className = `workspace-split mod-${node.direction}`;
    el.dataset.splitId = node.id;
    node.children.forEach((child, i) => {
      if (i > 0) {
        const handle = document.createElement('div');
        handle.className = 'workspace-split-handle workspace-leaf-resize-handle';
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
    const frag = template.content.cloneNode(true);
    // Avoid duplicate global IDs when cloning multiple leaves in split view.
    if (document.getElementById('graph-canvas')) {
      frag.querySelectorAll('#graph-canvas, #graph-filters').forEach(n => n.removeAttribute('id'));
    }
    el.appendChild(frag);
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
  const tabId = leaf.activeTabId;
  return closeWhenSaved(leaf.id, t => t.id === tabId, () => _closeTabNow(leaf.id, tabId));
}

function _closeTabNow(closedLeafId, tabId) {
  closeTabInLeaf(state.workspace, closedLeafId, tabId);
  // If closing the tab emptied the leaf, closeTabInLeaf/closeLeaf replaces it
  // with a fresh leaf (new id) — clean up the old leaf's orphaned CM6 instance
  // so it doesn't leak.
  if (!findNodeById(state.workspace.root, closedLeafId)) {
    unmountEditor(closedLeafId);
    disposeGraphLeaf(closedLeafId); // drop any graph state for the replaced leaf
    disposeCanvasLeaf(closedLeafId); // drop any canvas state for the replaced leaf
    if (typeof disposeWebViewerLeaf === 'function') disposeWebViewerLeaf(closedLeafId);
  }
  _afterTreeMutation(closedLeafId);
  requestSaveWorkspace();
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
  const viewWebviewer = _leafEl(leafId, 'view-webviewer');
  const viewPlugin    = _leafEl(leafId, 'view-plugin');

  // Hide all special views first; whichever registered view owns this tab's
  // type re-shows its own region from inside mount() below.
  editorContent?.classList.remove('hidden');
  viewGraph?.classList.add('hidden');
  viewCanvas?.classList.add('hidden');
  viewBase?.classList.add('hidden');
  viewWebviewer?.classList.add('hidden');
  viewPlugin?.classList.add('hidden');
  if (tab.type !== 'webviewer' && typeof hideWebViewerLeaf === 'function') hideWebViewerLeaf(leafId);
  const prevReg = getView(tab.type);
  if (!prevReg?._isPluginView && typeof window._unmountPluginViewInLeaf === 'function') {
    window._unmountPluginViewInLeaf(leafId);
  }

  // The empty-tab action menu belongs only to the 'empty' view; clear it here
  // so every other view starts clean (the 'empty' mount re-adds it).
  if (editorContent) {
    editorContent.classList.remove('has-empty-menu', 'has-attachment');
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
  window._syncLeafObsidianDom?.(leafId, tab);

  // Enable/disable reading-view toggle based on whether the active tab is a note.
  const canRead = tab.type === 'md';
  const leafNode = document.querySelector(`.workspace-leaf[data-leaf-id="${CSS.escape(String(leafId))}"]`);
  leafNode?.querySelectorAll('[data-action="toggle-reading-view"]').forEach(b => { b.disabled = !canRead; });
  if (leafId === _activeLeaf().id) {
    document.querySelectorAll('#header-tabs [data-action="toggle-reading-view"]').forEach(b => { b.disabled = !canRead; });
    window._emitWorkspaceActiveChange?.();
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
    if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
    if (typeof updateViewModeStatus === 'function') updateViewModeStatus();
  }
  renderPropertiesPanel(leafId);
  _teardownGraph(leafId);
  disposeCanvasLeaf(leafId);
}



// Resolve the display title for a tab, i18n-aware. Both renderTabs and
// _showTabOverflowMenu need the same "New tab"/"Welcome" -> localized key
// mapping — extracted here to keep them in sync.
function _tabDisplayTitle(tab) {
  if (tab.title === 'New tab') return I18n.t('tabs.new_tab');
  if (tab.title === 'Welcome') return I18n.t('tabs.welcome');
  return tab.title;
}

// Renders `leafId`'s (default: the focused leaf's) own tab strip from its own
// tabs — each leaf's .tab-bar is scoped to that leaf, so re-rendering one
// leaf's tabs must never touch another leaf's tab-bar.
// Obsidian keeps a tab's header element, Jasper builds it again on every
// render. What a plugin changed in it (Iconize's file icons, Excalidraw's
// title color) is carried over while the tab shows the same file.
function _pluginTabHeaders(bar) {
  const out = new Map();
  bar.querySelectorAll('.tab').forEach(el => {
    const icon = el.querySelector('.tab-icon-slot');
    const title = el.querySelector('.tab-title');
    if (!icon || !title) return;
    const iconChanged = icon.innerHTML !== el._ownIcon || icon.getAttribute('style');
    if (iconChanged || title.getAttribute('style')) {
      out.set(el.dataset.tab, { path: el.dataset.path, icon: iconChanged ? icon : null, titleStyle: title.style.cssText });
    }
  });
  return out;
}

function _restorePluginTabHeader(el, kept) {
  const icon = el.querySelector('.tab-icon-slot');
  el._ownIcon = icon.innerHTML;
  if (!kept || kept.path !== el.dataset.path) return;
  if (kept.icon) icon.replaceWith(kept.icon);
  if (kept.titleStyle) el.querySelector('.tab-title').style.cssText = kept.titleStyle;
}

function renderTabs(leafId) {
  leafId = leafId || _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf) return;
  const bar = _tabBarEl(leafId);
  if (!bar) return;
  bar.parentElement?.querySelectorAll(':scope > .tab-overflow').forEach(t => t.remove());
  const newTabBtn = bar.querySelector('.tab-new');
  const kept = _pluginTabHeaders(bar);
  bar.querySelectorAll('.tab, .tab-overflow').forEach(t => t.remove());

  leaf.tabs.forEach(tab => {
    const isActive = tab.id === leaf.activeTabId;
    const el = document.createElement('div');
    el.className = 'tab workspace-tab-header' + (isActive ? ' tab-active is-active' : '');
    el.dataset.tab = tab.id;
    el.draggable = true;
    el.setAttribute('role', 'tab');
    el.setAttribute('tabindex', '0');
    el.setAttribute('aria-selected', isActive ? 'true' : 'false');
    
    const displayTitle = _tabDisplayTitle(tab);
    
    // Registry dispatch (EH-0003): a registered view type's own icon wins;
    // tab.icon happens to equal tab.type for today's built-ins (graph/canvas
    // tabs set icon: 'graph'/'canvas'), so this fallback chain is unchanged
    // for them until they're moved into registered entries.
    const registeredView = getView(tab.type);
    const icon = (registeredView && registeredView.icon) || TAB_ICONS[tab.icon] || TAB_ICONS.md;
    el.innerHTML = `
      <span class="tab-icon-slot workspace-tab-header-inner-icon">${icon}</span><span class="tab-title workspace-tab-header-inner-title">${_escapeHtml(displayTitle)}${tab.dirty ? ' •' : ''}</span>
      ${isActive ? `<button class="tab-close workspace-tab-header-inner-close-button" title="${_escapeHtml(I18n.t("commands.close-tab"))}" aria-label="${_escapeHtml(I18n.t("commands.close-tab"))}" data-i18n-title="commands.close-tab" data-i18n-aria-label="commands.close-tab">×</button>` : ''}
    `;
    el.dataset.path = tab.path || '';
    _restorePluginTabHeader(el, kept.get(tab.id));
    bar.insertBefore(el, newTabBtn);
  });

  // Tab-bar overflow (L3 EH-0006): .tab-bar has overflow-x:auto with its
  // scrollbar hidden (see layout.css), so tabs beyond the strip's visible
  // width hard-clip with no affordance. Insert a .tab-overflow indicator,
  // scoped to THIS leaf's own bar, whenever its content overflows — never a
  // module-level singleton, since split panes each have their own strip.
  // The click affordance (menu of hidden tabs) lands in a follow-up bite.
  if (bar.scrollWidth > bar.clientWidth) {
    const overflowBtn = document.createElement('button');
    overflowBtn.className = 'tab-overflow';
    overflowBtn.type = 'button';
    overflowBtn.dataset.action = 'tab-overflow';
    overflowBtn.textContent = '⋯';
    const moreTabs = I18n.t('tabs.more_tabs');
    overflowBtn.title = moreTabs;
    overflowBtn.setAttribute('aria-label', moreTabs);
    overflowBtn.setAttribute('data-i18n-title', 'tabs.more_tabs');
    overflowBtn.setAttribute('data-i18n-aria-label', 'tabs.more_tabs');
    if (newTabBtn) {
      bar.insertBefore(overflowBtn, newTabBtn);
    } else {
      bar.insertAdjacentElement('afterend', overflowBtn);
    }
  }
}

// Click affordance for the .tab-overflow indicator inserted above: lists every
// tab in `leafId` that isn't fully within the tab-bar's current scroll
// viewport (not just tabs past the end — a mid-scroll bar can also hide tabs
// off the LEFT edge) and lets the user jump straight to one. Reuses the
// existing context-menu widget (modals_common.js) rather than a bespoke
// dropdown.
function _showTabOverflowMenu(leafId, anchorEl) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const bar = _tabBarEl(leafId);
  if (!leaf || !bar) return;
  const visibleLeft = bar.scrollLeft;
  const visibleRight = bar.scrollLeft + bar.clientWidth;
  const items = [];
  bar.querySelectorAll('.tab').forEach(el => {
    const tabId = el.dataset.tab;
    const tab = leaf.tabs.find(t => t.id === tabId);
    if (!tab) return;
    const fullyVisible = el.offsetLeft >= visibleLeft && (el.offsetLeft + el.offsetWidth) <= visibleRight;
    if (fullyVisible) return;
    const title = _tabDisplayTitle(tab);
    items.push({
      label: title + (tab.dirty ? ' •' : ''),
      action: () => {
        leaf.activeTabId = tab.id;
        renderTabs(leafId);
        renderEditorForActiveTab(leafId);
        requestSaveWorkspace();
        const refreshedBar = _tabBarEl(leafId);
        const tabEl = refreshedBar && refreshedBar.querySelector(`.tab[data-tab="${CSS.escape(tab.id)}"]`);
        if (tabEl) tabEl.scrollIntoView({ inline: 'nearest', block: 'nearest' });
      }
    });
  });
  if (!items.length) return;
  const rect = anchorEl.getBoundingClientRect();
  showContextMenu(rect.left, rect.bottom + 4, items);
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
// `opts.leafId` opens in that pane instead of the focused one and focuses it,
// unless `opts.active` is false (plugins: WorkspaceLeaf.openFile). There an
// empty tab the pane shows is filled, not left behind.
// Returns a promise that settles once a note's text is loaded, or could not be
// (the user has been told). Other file types load in their own views.
function openFileInEditor(name, path, lineNo, opts) {
  opts = opts || {};
  const target = opts.leafId ? findNodeById(state.workspace.root, opts.leafId) : null;
  let leaf = target || _activeLeaf();
  if (target && opts.active !== false) state.workspace.activeLeafId = target.id;
  const blankAt = target ? leaf.tabs.findIndex(t => t.id === leaf.activeTabId && t.type === 'empty') : -1;
  const goToLine = () => {
    if (lineNo > 0) _scrollEditorToLine(lineNo, leaf.id, opts.active === false);
  };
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
  // Images, audio, video and PDFs are previewed, never read as text.
  const isMedia = typeof path === 'string' && _attachmentKind(path) !== null;

  // 'graph' tabs are excluded from path/title matching (they carry no
  // `path`, so they'd only ever match by title, which risks a false
  // positive against a same-named note); 'canvas'/'base' tabs match by path
  // like 'md' tabs do, so reopening the same file reuses its tab instead of
  // piling up duplicates.
  const existingTab = opts.newTab || blankAt !== -1 ? null : leaf.tabs.find(t =>
    t.type !== 'graph' &&
    (path ? t.path === path : t.title === name));
  if (existingTab) {
    leaf.activeTabId = existingTab.id;
    renderTabs(leaf.id);
    renderEditorForActiveTab(leaf.id);
    goToLine();
    updateBacklinkCount();
    renderBacklinksPanel();
    if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
    renderPropertiesPanel(leaf.id);
    requestSaveWorkspace();
    // Still being read (a restored tab, or a second open): scroll after that.
    return existingTab._loading ? existingTab._loading.then(goToLine) : Promise.resolve();
  }

  const id = _nextWorkspaceId('tab');
  const tab = isCanvas
    ? { id, title: name, type: 'canvas', icon: 'canvas', path: path || null, dirty: false, content: null }
    : isBase
      ? { id, title: name, type: 'base', icon: 'base', path: path || null, dirty: false, content: null }
      : isMedia
        ? { id, title: name, type: 'attachment', path, dirty: false, content: null }
        : { id, title: name, type: 'md', path: path || null, dirty: false, content: path ? null : '' };
  const cfg = state.vaultConfig || {};
  // Settings > Editor > Default view for new tabs. 'editing' leaves both
  // flags unset so the tab follows default_edit_mode.
  if (tab.type === 'md' && tab.path) {
    if (cfg.default_view_mode === 'reading') tab.readingView = true;
    else if (cfg.default_view_mode === 'source') tab.sourceMode = true;
  }
  if (blankAt !== -1) leaf.tabs.splice(blankAt, 1, tab);
  else leaf.tabs.push(tab);
  // Settings > Editor > Always focus new tabs: off means an explicit
  // "open in new tab" lands in the background. Plain opens and splits always
  // focus (there is no other tab to stay on in a fresh split).
  const background = opts.newTab && !opts.splitDirection && cfg.always_focus_new_tabs === false
    && leaf.activeTabId != null;
  if (background) {
    renderTabs(leaf.id);
    requestSaveWorkspace();
    if (path && !isCanvas && !isBase && !isMedia) {
      return api.readFile(path).then(text => {
        tab.content = text;
        tab._version = (tab._version || 0) + 1;
      })
        .catch(err => showToast(I18n.t('toast.open_failed', { reason: err.message || err.code })));
    }
    return Promise.resolve();
  }
  leaf.activeTabId = id;
  renderTabs(leaf.id);
  // This read is the tab's load, so the md mount must not start another.
  let loaded = Promise.resolve();
  if (tab.type === 'md' && path) {
    loaded = tab._loading = api.readFile(path)
      .then(text => {
        tab._loading = null;
        tab.content = text;
        tab._version = (tab._version || 0) + 1;
        // A plugin may have switched this tab to its own view while the read
        // was in flight; re-rendering would mount that view twice.
        if (leaf.activeTabId === tab.id && tab.type === 'md') {
          renderEditorForActiveTab(leaf.id);
          goToLine();
          return window._offerNoteToPlugins?.(leaf.id, path);
        }
      })
      .catch(err => {
        tab._loading = null;
        showToast(I18n.t('toast.open_failed', { reason: err.message || err.code }));
      });
  }
  renderEditorForActiveTab(leaf.id);
  requestSaveWorkspace();

  // Canvas tabs load and parse their own content inside
  // registerView('canvas').mount (_loadCanvasTab), fired by
  // renderEditorForActiveTab above: reading it here too would race that read.
  // Base tabs likewise query their rows in their mount (_loadBaseTab).
  if (path) {
    // Refresh the backlink count + backlinks list for the newly-active file (EH-0019).
    updateBacklinkCount();
    renderBacklinksPanel();
    if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
    renderPropertiesPanel(leaf.id);
  }
  return loaded;
}
