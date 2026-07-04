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

// ── Workspace layout persistence (.jasper/workspace.json, EH-0013) ───────
// Mirrors hotkeys.js's loadHotkeys/_requestSaveHotkeys/flushHotkeysNow shape.
// Lives here (not actions.js) so every fixture that loads views.js to
// exercise openFileInEditor/closeActiveTab/setLeftPanel has it available too.
// Load the per-vault workspace split-tree from the backend after a vault
// opens. No-op outside the Tauri runtime. Non-fatal on error: state.workspace
// keeps whatever it already had (the in-memory default seeded at startup).
async function loadWorkspace() {
  if (!window.__TAURI__) return;
  try {
    const doc = await api.getWorkspace();
    state.workspace = deserializeWorkspace(doc);
    // Apply the restored sidebar state without re-triggering a save of what
    // was just loaded.
    setLeftPanel(!state.workspace.leftSidebar.collapsed, { silent: true });
    setRightPanel(!state.workspace.rightSidebar.collapsed, { silent: true });
  } catch (err) {
    console.warn('[workspace] getWorkspace failed, keeping current layout:', err);
  }
}

// Debounced flush to .jasper/workspace.json via the save_workspace command.
// A burst of splits/resizes/tab-switches coalesces into one atomic write.
// Skipped silently outside the Tauri runtime or when no vault is open.
const WORKSPACE_SAVE_DEBOUNCE_MS = 1000;
let _workspaceSaveTimer = null;
function requestSaveWorkspace() {
  if (!window.__TAURI__) return;
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = setTimeout(_flushWorkspaceToBackend, WORKSPACE_SAVE_DEBOUNCE_MS);
}

function _flushWorkspaceToBackend() {
  api.setWorkspace(serializeWorkspace(state.workspace)).catch(err => {
    console.warn('[workspace] setWorkspace failed:', err);
  });
  api.saveWorkspace().catch(err => {
    console.warn('[workspace] saveWorkspace failed:', err);
  });
}

// Immediately flush any pending debounced workspace save against the
// CURRENTLY active vault, cancelling the timer. Call before switching to a
// different vault (e.g. `cli://open-vault`) — mirrors flushHotkeysNow()'s
// reasoning: otherwise a split/resize made in the outgoing vault's debounce
// window is silently lost or misdirected at the new vault.
function flushWorkspaceNow() {
  if (!window.__TAURI__) return;
  if (_workspaceSaveTimer === null) return;
  clearTimeout(_workspaceSaveTimer);
  _workspaceSaveTimer = null;
  _flushWorkspaceToBackend();
}

// Find the DOM element with `data-role="role"` inside the given leaf's
// rendered subtree. Every leaf clones the same #workspace-leaf-template, so
// its internal roles (tab-bar, editor-content, editor-body, ...) are never
// globally-unique ids — they must be looked up scoped to one leaf's DOM.
function _leafEl(leafId, role) {
  const leafNode = document.querySelector(`.workspace-leaf[data-leaf-id="${CSS.escape(String(leafId))}"]`);
  return leafNode ? leafNode.querySelector(`[data-role="${role}"]`) : null;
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
  }
  _afterTreeMutation(closedLeafId);
  requestSaveWorkspace();
}

// ── Left panel toggle ────────────────────────────────────
function setLeftPanel(open, opts) {
  opts = opts || {};
  state.leftPanelOpen = open;
  $('left-panel').classList.toggle('collapsed', !open);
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
  if (rightPanel) rightPanel.classList.toggle('collapsed', !open);
  if (state.workspace) {
    state.workspace.rightSidebar = { collapsed: !open };
    if (!opts.silent) requestSaveWorkspace();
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
  const titleEl       = _leafEl(leafId, 'active-file-title');
  const inlineTitleEl = _leafEl(leafId, 'inline-title');
  // The footer status bar (word/char/backlink counts) is a single global
  // instance bound to whichever pane last had focus — only refresh it for
  // that pane, not for every leaf renderWorkspaceTree() happens to iterate.
  const isFocused = leafId === state.workspace.activeLeafId;

  // Hide all special views first
  editorContent?.classList.remove('hidden');
  viewGraph?.classList.add('hidden');
  viewCanvas?.classList.add('hidden');

  if (tab.type === 'graph') {
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // graph view owns the area
    viewGraph?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = 'Graph view';
    // Start graph animation. leafId is threaded so drawGraph resolves THIS
    // leaf's canvas via _leafEl (the template's data-role, not a global id).
    setTimeout(() => drawGraph(leafId), 50);
  } else if (tab.type === 'canvas') {
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // canvas view owns the area
    viewCanvas?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = tab.title;
    // Leaving the graph tab: cancel the rAF loop AND abort the interaction
    // listeners (one call drops every handler drawGraph attached).
    _teardownGraph(leafId);
  } else {
    // Normal markdown or empty tab
    if (tab.type === 'empty') {
      if (titleEl) titleEl.textContent = 'New tab';
      if (inlineTitleEl) inlineTitleEl.textContent = '';
      _exitReadingView(leafId);
      unmountEditor(leafId);
    } else {
      if (titleEl) titleEl.textContent = tab.title + (tab.dirty ? ' •' : '');
      if (inlineTitleEl) inlineTitleEl.textContent = tab.title;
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
      // Refresh this leaf's own properties panel and (if focused) the
      // singular backlink count + backlinks list (no-op for non-vault tabs).
      if (isFocused) {
        updateBacklinkCount();
        renderBacklinksPanel();
      }
      renderPropertiesPanel(leafId);
    }
    // Leaving the graph tab: cancel the rAF loop AND abort interaction
    // listeners (one _teardownGraph() call drops every handler).
    _teardownGraph(leafId);
  }
}

// ── Tab rendering ────────────────────────────────────────
const TAB_ICONS = {
  graph:  `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><circle cx="12" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/><line x1="12" y1="7" x2="5" y2="17"/><line x1="12" y1="7" x2="19" y2="17"/></svg>`,
  canvas: `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`,
  md:     `<svg viewBox="0 0 24 24" style="width:12px;height:12px;margin-right:4px"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`,
};

// Renders `leafId`'s (default: the focused leaf's) own tab strip from its own
// tabs — each leaf's .tab-bar is scoped to that leaf, so re-rendering one
// leaf's tabs must never touch another leaf's tab-bar.
function renderTabs(leafId) {
  leafId = leafId || _activeLeaf().id;
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf) return;
  const bar = _leafEl(leafId, 'tab-bar');
  if (!bar) return;
  bar.querySelectorAll('.tab').forEach(t => t.remove());
  const newTabBtn = bar.querySelector('.tab-new');

  leaf.tabs.forEach(tab => {
    const isActive = tab.id === leaf.activeTabId;
    const el = document.createElement('div');
    el.className = 'tab' + (isActive ? ' tab-active' : '');
    el.dataset.tab = tab.id;
    const icon = TAB_ICONS[tab.icon] || TAB_ICONS.md;
    el.innerHTML = `
      ${icon}<span class="tab-title">${_escapeHtml(tab.title)}${tab.dirty ? ' •' : ''}</span>
      ${isActive ? '<button class="tab-close" title="Close tab">×</button>' : ''}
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
  const existingTab = opts.newTab ? null : leaf.tabs.find(t =>
    t.type !== 'graph' && t.type !== 'canvas' &&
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
  const tab = { id, title: name, type: 'md', path: path || null, dirty: false, content: '' };
  leaf.tabs.push(tab);
  leaf.activeTabId = id;
  renderTabs(leaf.id);
  renderEditorForActiveTab(leaf.id);
  requestSaveWorkspace();

  // Load real contents for vault-backed tabs.
  if (path) {
    api.readFile(path)
      .then(text => {
        tab.content = text;
        if (leaf.activeTabId === tab.id) {
          renderEditorForActiveTab(leaf.id);
          if (lineNo && lineNo > 0) _scrollEditorToLine(lineNo, leaf.id);
        }
      })
      .catch(err => showToast(`Open failed: ${err.message || err.code}`));

    // Refresh the backlink count + backlinks list for the newly-active file (EH-0019).
    updateBacklinkCount();
    renderBacklinksPanel();
    renderPropertiesPanel(leaf.id);
  }
}
