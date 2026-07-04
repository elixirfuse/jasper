/* ═══════════════════════════════════════════════════════
   JASPER UI — views.js
   File tree, tabs, editor area rendering, sidebar toggle,
   word/char count.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── CodeMirror 6 editor handles (EH-0013: one per visible leaf) ─────────
// Each pane (leaf) showing an editable markdown tab gets its own live CM6
// instance, keyed by leaf id. A single shared instance (the old `editorHandle`,
// reused/reconfigured across tab switches) can't survive real splitting: two
// panes showing two files must both be simultaneously editable, and pooling
// would mean only one pane is ever actually live. A leaf has no entry outside
// Tauri (headless tests inject a stub or none) or when its active view is
// reading/graph/canvas.
const editorHandles = new Map();
function getEditorHandle(leafId) {
  return editorHandles.get(leafId) || null;
}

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

// Mount (or reconfigure) the CM6 editor for `docText` inside #editor-body for
// `leafId`. Returns the handle. Outside Tauri (no window.JasperEditor) this is
// a no-op and returns null — headless tests stub JasperEditor themselves.
// NOTE: #editor-body is still a single global id — correct as long as only one
// leaf is ever visible at a time (true until splitting is wired, EH-0013 step 6).
function mountEditor(leafId, docText) {
  const host = _leafEl(leafId, 'editor-body');
  if (!host) return null;
  const CM = window.JasperEditor;
  if (!CM || typeof CM.create !== 'function') return null;

  // Reuse this leaf's existing handle across tab switches when possible; tear
  // it down and recreate only if it was destroyed (e.g. after reading view).
  let handle = editorHandles.get(leafId);
  if (handle) {
    handle.setDoc(docText || '');
    return handle;
  }

  handle = CM.create(host, {
    initialDoc: docText || '',
    onChange: (doc) => onEditorDocChange(leafId, doc),
    onLinkClick: (href) => onEditorLinkClick(href),
  });
  editorHandles.set(leafId, handle);
  return handle;
}

// Tear down `leafId`'s CM6 editor (called when leaving edit mode for reading/graph).
function unmountEditor(leafId) {
  const handle = editorHandles.get(leafId);
  if (handle) {
    handle.destroy();
    editorHandles.delete(leafId);
  }
}

// Toggle Vim keymap for the active (and future) edit tabs. Persisted to
// localStorage so it survives reloads (matches EH-0010's localStorage["vim"]).
function toggleVimMode(on) {
  const enabled = on != null ? on : !state.vimMode;
  state.vimMode = enabled;
  try { localStorage.setItem('jasper.vim', enabled ? '1' : '0'); } catch (_) {}
  // Apply to every live editor instance (every open pane), and stamp every
  // open tab (across every leaf) so switching tabs or opening a new pane
  // keeps it.
  editorHandles.forEach(handle => handle.reconfigure({ vim: enabled }));
  _allTabs().forEach(t => { t.vim = enabled; });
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

// Wrap (or unwrap) the CM6 selection with a marker pair (EH-0016 ⌘B/⌘I bold/
// italic). If the selection already has the marker on both sides, it is removed
// (toggle off). Operates through the live editor handle's CM6 view dispatch; a
// no-op when no editor is mounted (e.g. reading/graph view).
function wrapSelection(marker) {
  const handle = getEditorHandle(_activeLeaf().id);
  if (!handle) return;
  const view = handle._view && handle._view();
  if (!view) return;
  const editorState = view.state;
  const changes = editorState.changeByRange((range) => {
    const { from, to } = range;
    const hasSel = to > from;
    const selText = editorState.sliceDoc(from, to);
    // Detect an existing wrap to toggle off: marker before `from` and after `to`.
    const before = editorState.sliceDoc(Math.max(0, from - marker.length), from);
    const after = editorState.sliceDoc(to, Math.min(editorState.doc.length, to + marker.length));
    let isExactWrap = before === marker && after === marker;
    // A single-char marker ('*' for italic) can false-positive inside a
    // longer same-character run ('**' bold, '***' bold+italic): e.g.
    // selecting "bold" in "**bold**" and toggling italic would otherwise
    // match `before`/`after` against one asterisk of the bold pair and
    // incorrectly strip it. Guard by checking one character further out
    // isn't the same character too — if it is, `before`/`after` are just the
    // tail/head of a longer run, not an exact match for this marker.
    if (isExactWrap && marker.length === 1) {
      const outerBefore = editorState.sliceDoc(Math.max(0, from - 2), Math.max(0, from - 1));
      const outerAfter = editorState.sliceDoc(Math.min(editorState.doc.length, to + 1), Math.min(editorState.doc.length, to + 2));
      if (outerBefore === marker || outerAfter === marker) isExactWrap = false;
    }
    if (isExactWrap) {
      // Unwrap: delete both markers, keep the inner text.
      const insert = selText;
      const newFrom = from - marker.length;
      const newTo = to + marker.length;
      const sel = hasSel
        ? editorState.selection.constructor.range(newFrom + marker.length, newTo - marker.length)
        : editorState.selection.constructor.range(newFrom, newFrom);
      return { changes: { from: newFrom, to: newTo, insert }, range: sel };
    }
    // Wrap: insert marker pair around the selection (or at the cursor for an
    // empty selection, leaving the cursor between the markers).
    const insert = marker + selText + marker;
    const sel = hasSel
      ? editorState.selection.constructor.range(from + marker.length, to + marker.length)
      : editorState.selection.constructor.range(from + marker.length, from + marker.length);
    return { changes: { from, to, insert }, range: sel };
  });
  view.dispatch(changes);
  view.focus();
}

// Debounced-save hook fired by CM6's updateListener on every doc change.
// Mirrors the old contenteditable onEditorInput path: dirty-flag the active
// tab, update word count, schedule a debounced write. One timer per leaf (not
// a single shared timer) — two panes editing concurrently must not cancel or
// delay each other's save.
const editorSaveTimers = new Map();
const EDITOR_SAVE_DELAY = 500;
// `leafId` identifies which pane's CM6 instance fired the change (threaded
// through from mountEditor's onChange closure).
function onEditorDocChange(leafId, doc) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (tab) tab.content = doc;
  updateWordCountFromDoc(doc);
  if (!tab || tab.path == null) return; // only vault-backed files persist
  if (!tab.dirty) {
    tab.dirty = true;
    renderTabs(leafId);
    const titleEl = _leafEl(leafId, 'active-file-title');
    if (titleEl) titleEl.textContent = tab.title + ' •';
  }
  clearTimeout(editorSaveTimers.get(leafId));
  editorSaveTimers.set(leafId, setTimeout(() => saveActiveTab(tab.id, leafId), EDITOR_SAVE_DELAY));
}

// Click an internal link in the editor: route through openFileInEditor.
function onEditorLinkClick(href) {
  // data-wikilink holds the raw target text; resolve to a vault file by stem.
  const target = href;
  const file = VAULT.find(f => {
    const stem = f.name.replace(/\.(md|canvas)$/i, '');
    return stem.toLowerCase() === target.toLowerCase();
  });
  if (file) {
    const displayName = file.name.replace(/\.(md|canvas)$/i, '');
    openFileInEditor(displayName, file.rel_path);
  }
}

// ── File tree ────────────────────────────────────────────
// Determines whether an item at `childDepth` is a visible descendant of a
// folder at `parentDepth`.  We walk the flat array: a folder is collapsed
// when item.open === false, so any node whose parent folder is collapsed
// should be hidden.
function isNodeVisible(index) {
  const item = VAULT[index];
  // Walk backwards; any ancestor folder that is closed hides this node.
  for (let i = index - 1; i >= 0; i--) {
    const ancestor = VAULT[i];
    if (ancestor.depth < item.depth && ancestor.type === 'folder') {
      // This is the nearest ancestor folder at the relevant depth.
      if (ancestor.open === false) return false;
      // Keep checking further ancestors.
    }
  }
  return true;
}

function renderFileTree() {
  const tree = $('file-tree');
  tree.innerHTML = '';

  if (VAULT.length === 0) {
    // No vault selected — placeholder rendered by bite 3 (renderFileTreePlaceholder).
    renderFileTreePlaceholder(tree);
    return;
  }

  VAULT.forEach((item, index) => {
    if (!isNodeVisible(index)) return;

    const el = document.createElement('div');
    el.className = `file-item depth-${item.depth}`;
    el.style.paddingLeft = `${8 + item.depth * 16}px`;

    if (item.type === 'folder') {
      // Chevron rotates when folder is open.
      const chevronClass = item.open ? 'folder-chevron open' : 'folder-chevron';
      el.innerHTML = `
        <svg class="${chevronClass}" viewBox="0 0 24 24" style="flex-shrink:0;transition:transform 0.15s"><polyline points="9 18 15 12 9 6"/></svg>
        <svg viewBox="0 0 24 24" style="flex-shrink:0"><path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/></svg>
        <span>${_escapeHtml(item.name)}</span>
      `;
      el.addEventListener('click', () => {
        // Toggle the open flag and re-render so children appear/disappear.
        item.open = !item.open;
        renderFileTree();
      });
    } else {
      const icon = item.name.endsWith('.canvas')
        ? `<svg viewBox="0 0 24 24"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
        : `<svg viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
      const displayName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      el.innerHTML = `${icon}<span>${_escapeHtml(displayName)}</span>`;

      el.addEventListener('click', () => {
        $$('.file-item').forEach(e => e.classList.remove('active'));
        el.classList.add('active');
        openFileInEditor(displayName, item.rel_path);
      });
    }

    el.addEventListener('contextmenu', e => {
      e.preventDefault();
      const relPath = item.rel_path;
      const openName = item.name.replace(/\.md$/, '').replace(/\.canvas$/, '');
      const isFile = item.type !== 'folder';
      showContextMenu(e.clientX, e.clientY, [
        ...(isFile ? [
          { label: 'Open in new tab', action: () => openFileInEditor(openName, relPath, null, { newTab: true }) },
          { label: 'Open to the right', action: () => openFileInEditor(openName, relPath, null, { splitDirection: 'horizontal' }) },
          null,
        ] : []),
        { label: 'Copy path' },
        { label: 'Copy vault relative path' },
        null,
        {
          label: 'Rename',
          action: () => startRename(item, relPath, el),
        },
        { label: 'Delete', danger: true },
        null,
        { label: 'Reveal in Finder' },
      ]);
    });

    tree.appendChild(el);
  });
}

// ── Rename with [[wikilink]] rewriting (EH-0019) ─────────
// Prompt for a new name, rename on the backend (which also rewrites any
// [[wikilinks]] pointing at the old name across the vault), refresh the tree,
// and toast how many links were updated.
async function startRename(item, relPath, el) {
  const isFolder = item.type === 'folder';
  const hasExt = /\.[^/]+$/.test(relPath);
  // Strip the extension for the editable prompt value (matches Obsidian UX).
  const current = hasExt ? relPath.replace(/\.[^/]+$/, '') : relPath;
  const newName = window.prompt('New name:', current);
  if (newName == null || newName.trim() === '' || newName.trim() === current) return;

  // Re-attach the original extension for files (folders have none).
  let newRel = newName.trim();
  if (!isFolder && hasExt) {
    const ext = relPath.match(/\.[^/]+$/)[0];
    if (!newRel.toLowerCase().endsWith(ext.toLowerCase())) newRel += ext;
  }

  if (!window.__TAURI__) return; // headless: no backend
  try {
    const res = await api.renameEntry(relPath, newRel, true);
    if (res.links_rewritten > 0) {
      showToast(`Renamed and updated ${res.links_rewritten} link${res.links_rewritten !== 1 ? 's' : ''}.`);
    } else {
      showToast('Renamed.');
    }
    // Refresh the tree from the backend (paths/links may have changed).
    const nodes = await api.readVaultTree();
    const openFolders = new Set(VAULT.filter(n => n.type === 'folder' && n.open).map(n => n.rel_path));
    VAULT = nodes.map(n => ({
      type: n.kind, name: n.name, rel_path: n.rel_path, depth: n.depth,
      open: n.kind === 'folder' ? openFolders.has(n.rel_path) : undefined,
    }));
    renderFileTree();
    updateBacklinkCount();
    renderPropertiesPanel();
  } catch (err) {
    showToast(`Rename failed: ${err.message || err.code}`);
  }
}

// ── No-vault placeholder ─────────────────────────────────
function renderFileTreePlaceholder(tree) {
  const wrapper = document.createElement('div');
  wrapper.className = 'file-tree-empty';
  wrapper.innerHTML = `
    <p style="margin:0 0 10px;">No vault open</p>
    <button class="open-vault-btn" type="button">Open vault</button>
  `;
  wrapper.querySelector('.open-vault-btn').addEventListener('click', async () => {
    try {
      const nodes = await api.selectVault();
      if (!nodes) return; // user cancelled
      VAULT = nodes.map(n => ({
        type:     n.kind,
        name:     n.name,
        rel_path: n.rel_path,
        depth:    n.depth,
        open:     n.kind === 'folder' ? false : undefined,
      }));
      // Load the per-vault config (EH-0015 §2) so appearance/delete-mode
      // controls apply and persist for this session — without this, this
      // being the only vault-open path besides startup auto-open, every
      // change made after opening a vault this way would silently no-op.
      await _loadAndApplyVaultConfig();
    } catch (err) {
      console.error('selectVault failed:', err);
    }
    renderFileTree();
  });
  tree.appendChild(wrapper);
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

    // Refresh the backlink count for the newly-active file (EH-0019).
    updateBacklinkCount();
    renderPropertiesPanel(leaf.id);
  }
}

// Scroll `leafId`'s editor body to the given 1-based line number.
// Works by counting text-node newlines in the contenteditable body; when the
// target line's text node is found it is scrolled into view.
function _scrollEditorToLine(lineNo, leafId) {
  const body = _leafEl(leafId, 'editor-body');
  if (!body) return;
  const text = body.innerText || '';
  const lines = text.split('\n');
  if (lineNo > lines.length) return;

  // Sum character offsets up to the target line to find the approximate
  // vertical position. We use a Range to locate the character and call
  // scrollIntoView on the nearest element ancestor.
  let charOffset = 0;
  for (let i = 0; i < lineNo - 1; i++) {
    charOffset += lines[i].length + 1; // +1 for the '\n'
  }

  // Walk text nodes to find where charOffset lands.
  const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
  let remaining = charOffset;
  let targetNode = null;
  let targetOffset = 0;
  let node;
  while ((node = walker.nextNode())) {
    if (remaining <= node.textContent.length) {
      targetNode = node;
      targetOffset = remaining;
      break;
    }
    remaining -= node.textContent.length;
  }

  if (!targetNode) return;

  try {
    const range = document.createRange();
    range.setStart(targetNode, targetOffset);
    range.collapse(true);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);

    // Scroll the selection into view.
    const el = targetNode.parentElement || body;
    el.scrollIntoView({ block: 'center', behavior: 'smooth' });
  } catch (_) {
    // Ignore range errors (e.g. offset out of bounds on edge cases).
  }
}

// Debounced write target (EH-0006). Persists a real-file tab's raw text and
// clears its dirty flag. On failure the tab stays dirty and an error surfaces.
// Never re-injects the editor body — doing so mid-typing would reset the caret.
async function saveActiveTab(tabId, leafId) {
  const leaf = leafId ? findNodeById(state.workspace.root, leafId) : _activeLeaf();
  const tab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!tab || tab.path == null || !tab.dirty) return;
  const snapshot = tab.content; // body may keep changing while the write is in flight
  try {
    await api.writeFile(tab.path, snapshot);
    // Only clear dirty if no newer edits arrived; otherwise a later debounce saves them.
    if (tab.content === snapshot) {
      tab.dirty = false;
      renderTabs(leaf.id);
      if (leaf.activeTabId === tab.id) {
        const titleEl = _leafEl(leaf.id, 'active-file-title');
        if (titleEl) titleEl.textContent = tab.title;
      }
    }
  } catch (err) {
    // Keep dirty=true so the next debounce retries; surface the failure.
    showToast(`Save failed: ${err.message || err.code}`);
  }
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
    // Start graph animation
    setTimeout(drawGraph, 50);
  } else if (tab.type === 'canvas') {
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // canvas view owns the area
    viewCanvas?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = tab.title;
    // Stop graph animation
    if (graphAnimFrame) { cancelAnimationFrame(graphAnimFrame); graphAnimFrame = null; }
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
      // singular backlink count (no-op for non-vault tabs).
      if (isFocused) updateBacklinkCount();
      renderPropertiesPanel(leafId);
    }
    // Stop graph animation
    if (graphAnimFrame) { cancelAnimationFrame(graphAnimFrame); graphAnimFrame = null; }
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

// ── Word count ────────────────────────────────────────────
// Counts from the CM6 doc when the editor is mounted, else from the body text.
function updateWordCount() {
  let text;
  const leafId = _activeLeaf().id;
  const handle = getEditorHandle(leafId);
  if (handle) {
    text = handle.getDoc();
  } else {
    const body = _leafEl(leafId, 'editor-body');
    text = body ? (body.innerText || '') : '';
  }
  _renderWordCount(text);
}

// Count from an explicit doc string (used by CM6's onChange, before the handle
// would be re-read).
function updateWordCountFromDoc(doc) {
  _renderWordCount(doc || '');
}

function _renderWordCount(text) {
  const words = text.trim() ? text.trim().split(/\s+/).length : 0;
  const chars = text.length;
  const wc = $('word-count');
  const cc = $('char-count');
  if (wc) wc.textContent = `${words} word${words !== 1 ? 's' : ''}`;
  if (cc) cc.textContent = `${chars} character${chars !== 1 ? 's' : ''}`;
}

// ── Backlink count (metadata cache, EH-0019) ───────────────
// Live backlink count for the active vault-backed file. Falls back to "0" and
// is hidden entirely for pathless/special tabs. Outside the Tauri runtime
// (headless tests) the count stays at its last value silently.
function updateBacklinkCount() {
  const el = $('backlink-count');
  if (!el) return;
  const tab = _activeTab();
  // Only real vault files have backlinks; graph/canvas/empty/pathless tabs show none.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    el.textContent = '0 backlinks';
    return;
  }
  if (!window.__TAURI__) return; // headless: leave default
  api.getBacklinks(tab.path)
    .then(hits => {
      const n = Array.isArray(hits) ? hits.length : 0;
      el.textContent = `${n} backlink${n !== 1 ? 's' : ''}`;
    })
    .catch(() => { /* transient; leave the previous count */ });
}

// ── Properties panel (metadata cache, EH-0019) ─────────────
// Renders `leafId`'s (default: the focused leaf's) own active tab's
// frontmatter (key/value rows) and tag chips into that leaf's own
// .properties-panel, read from the metadata cache via api.getFileMetadata().
// Per-leaf (not a singular global): each pane can show a different file, so
// each pane's panel reflects that leaf's own active tab. Hidden entirely for
// non-vault / special / empty tabs and in headless tests.
function renderPropertiesPanel(leafId) {
  leafId = leafId || _activeLeaf().id;
  const panel = _leafEl(leafId, 'properties-panel');
  if (!panel) return;
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  // Only real vault files carry metadata.
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty' || tab.path == null) {
    panel.classList.add('hidden');
    panel.innerHTML = '';
    return;
  }
  if (!window.__TAURI__) { panel.classList.add('hidden'); return; } // headless
  api.getFileMetadata(tab.path)
    .then(meta => {
      _fillPropertiesPanel(panel, meta || {});
    })
    .catch(() => { /* transient: leave the panel as-is */ });
}

// Build the properties-panel DOM from a FileMetadataView.
// Exposed (no underscore) so the headless test can call it directly with a
// fixture object, independent of the Tauri bridge.
function _fillPropertiesPanel(panel, meta) {
  const fm = meta.frontmatter || null;
  const tags = Array.isArray(meta.tags) ? meta.tags : [];
  const hasFrontmatter = fm && Object.keys(fm).length > 0;
  if (!hasFrontmatter && tags.length === 0) {
    panel.classList.add('hidden');
    panel.innerHTML = '';
    return;
  }
  panel.classList.remove('hidden');

  const parts = [];
  if (hasFrontmatter) {
    parts.push('<div class="properties-rows">');
    for (const [key, value] of Object.entries(fm)) {
      // Values are plain strings from the cache; escape before injecting.
      const k = _escapeHtml(key);
      const v = _escapeHtml(String(value));
      parts.push(
        `<div class="property-row"><span class="property-key">${k}</span>` +
        `<span class="property-value">${v}</span></div>`,
      );
    }
    parts.push('</div>');
  }
  if (tags.length > 0) {
    parts.push('<div class="properties-tags">');
    for (const tag of tags) {
      parts.push(`<span class="property-tag">#${_escapeHtml(tag)}</span>`);
    }
    parts.push('</div>');
  }
  panel.innerHTML = parts.join('');
}

// Minimal HTML escape for property values injected via innerHTML.
function _escapeHtml(s) {
  return String(s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

// ── Reading-view helpers ──────────────────────────────────
// Show an inert reading-view div with the rendered HTML for `tab`.
// Creates the div on first use; subsequent calls just update its innerHTML.
// The editor body is hidden but kept in the DOM so raw content is preserved.
function _showReadingView(tab, leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.add('hidden');
  // Reading view renders HTML, not an editable editor — tear down CM6.
  unmountEditor(leafId);

  const editorContent = _leafEl(leafId, 'editor-content');
  let rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (!rv && editorContent) {
    rv = document.createElement('div');
    rv.className = 'reading-view-body';
    editorContent.appendChild(rv);
  }
  if (!rv) return;
  rv.classList.remove('hidden');

  // Use cached rendered HTML when available; otherwise fetch from backend.
  if (tab._renderedHtml != null) {
    rv.innerHTML = tab._renderedHtml;
    return;
  }

  rv.innerHTML = '<p class="reading-view-loading">Rendering…</p>';
  api.renderMarkdown(tab.path)
    .then(html => {
      tab._renderedHtml = html;
      // Only inject if this tab is still that leaf's active reading tab.
      const leaf = findNodeById(state.workspace.root, leafId);
      const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
      if (activeTab && activeTab.id === tab.id && activeTab.readingView) {
        rv.innerHTML = html;
      }
    })
    .catch(err => {
      rv.innerHTML = `<p class="reading-view-error">Render failed: ${_escapeHtml(String(err.message || err.code))}</p>`;
    });
}

// Restore the normal editable editor body for `leafId`; hide the reading-view overlay.
function _exitReadingView(leafId) {
  const editorBody = _leafEl(leafId, 'editor-body');
  if (editorBody) editorBody.classList.remove('hidden');

  const editorContent = _leafEl(leafId, 'editor-content');
  const rv = editorContent ? editorContent.querySelector('.reading-view-body') : null;
  if (rv) rv.classList.add('hidden');
}

// Toggle reading view for the active tab and re-render. Called by the
// 'Toggle reading view' command (⌘E) in actions.js.
function toggleReadingView() {
  const tab = _activeTab();
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty') return;
  if (tab.path == null) return; // pathless tabs (e.g. Welcome) are not vault files

  tab.readingView = !tab.readingView;
  // Invalidate cached HTML so edits since last toggle are picked up.
  if (tab.readingView) tab._renderedHtml = null;
  renderEditorForActiveTab();
}
