/* ═══════════════════════════════════════════════════════
   JASPER UI — views.js
   File tree, tabs, editor area rendering, sidebar toggle,
   word/char count.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── CodeMirror 6 editor handle ───────────────────────────
// The CM6 editor (EH-0010) is mounted into #editor-body when a vault-backed
// tab is shown in an edit mode. `editorHandle` is null outside Tauri (headless
// tests inject a stub or none) or when the active view is reading/graph/canvas.
let editorHandle = null;

// Mount (or reconfigure) the CM6 editor for `docText` inside #editor-body.
// Returns the handle. Outside Tauri (no window.JasperEditor) this is a no-op
// and returns null — headless tests stub JasperEditor themselves.
function mountEditor(docText) {
  const host = $('editor-body');
  if (!host) return null;
  const CM = window.JasperEditor;
  if (!CM || typeof CM.create !== 'function') return null;

  // Reuse the existing handle across tab switches when possible; tear it down
  // and recreate only if it was destroyed (e.g. after reading view).
  if (editorHandle) {
    editorHandle.setDoc(docText || '');
    return editorHandle;
  }

  editorHandle = CM.create(host, {
    initialDoc: docText || '',
    onChange: (doc) => onEditorDocChange(doc),
    onLinkClick: (href) => onEditorLinkClick(href),
  });
  return editorHandle;
}

// Tear down the CM6 editor (called when leaving edit mode for reading/graph).
function unmountEditor() {
  if (editorHandle) {
    editorHandle.destroy();
    editorHandle = null;
  }
}

// Toggle Vim keymap for the active (and future) edit tabs. Persisted to
// localStorage so it survives reloads (matches EH-0010's localStorage["vim"]).
function toggleVimMode(on) {
  const enabled = on != null ? on : !state.vimMode;
  state.vimMode = enabled;
  try { localStorage.setItem('jasper.vim', enabled ? '1' : '0'); } catch (_) {}
  // Apply to the live editor and stamp every tab so switching tabs keeps it.
  if (editorHandle) editorHandle.reconfigure({ vim: enabled });
  state.tabs.forEach(t => { t.vim = enabled; });
}

// Close the active tab (EH-0016 ⌘W). Mirrors the tab-close click handler in
// actions.js: removes the tab, falls back to the last remaining tab, re-renders.
// No-op if there are no tabs (defensive — the hotkey can fire from any focus).
function closeActiveTab() {
  if (!state.tabs.length) return;
  const closingId = state.activeTabId;
  state.tabs = state.tabs.filter(t => t.id !== closingId);
  if (state.tabs.length) {
    state.activeTabId = state.tabs[state.tabs.length - 1].id;
  } else {
    state.activeTabId = null;
  }
  renderTabs();
  renderEditorForActiveTab();
}

// Wrap (or unwrap) the CM6 selection with a marker pair (EH-0016 ⌘B/⌘I bold/
// italic). If the selection already has the marker on both sides, it is removed
// (toggle off). Operates through the live editor handle's CM6 view dispatch; a
// no-op when no editor is mounted (e.g. reading/graph view).
function wrapSelection(marker) {
  if (!editorHandle) return;
  const view = editorHandle._view && editorHandle._view();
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
// tab, update word count, schedule a debounced write.
let _editorSaveTimer = null;
const EDITOR_SAVE_DELAY = 500;
function onEditorDocChange(doc) {
  const tab = state.tabs.find(t => t.id === state.activeTabId);
  if (tab) tab.content = doc;
  updateWordCountFromDoc(doc);
  if (!tab || tab.path == null) return; // only vault-backed files persist
  if (!tab.dirty) {
    tab.dirty = true;
    renderTabs();
    $('active-file-title').textContent = tab.title + ' •';
  }
  clearTimeout(_editorSaveTimer);
  _editorSaveTimer = setTimeout(() => saveActiveTab(tab.id), EDITOR_SAVE_DELAY);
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
        $('active-file-title').textContent = displayName;
        openFileInEditor(displayName, item.rel_path);
      });
    }

    el.addEventListener('contextmenu', e => {
      e.preventDefault();
      const relPath = item.rel_path;
      showContextMenu(e.clientX, e.clientY, [
        { label: 'Open in new tab' },
        { label: 'Open to the right' },
        null,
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
function openFileInEditor(name, path, lineNo) {
  const existingTab = state.tabs.find(t =>
    t.type !== 'graph' && t.type !== 'canvas' &&
    (path ? t.path === path : t.title === name));
  if (existingTab) {
    state.activeTabId = existingTab.id;
    renderTabs();
    renderEditorForActiveTab();
    if (lineNo && lineNo > 0) _scrollEditorToLine(lineNo);
    updateBacklinkCount();
    renderPropertiesPanel();
    return;
  }

  const id = 'tab-' + Date.now();
  const tab = { id, title: name, type: 'md', path: path || null, dirty: false, content: '' };
  state.tabs.push(tab);
  state.activeTabId = id;
  renderTabs();
  renderEditorForActiveTab();

  // Load real contents for vault-backed tabs.
  if (path) {
    api.readFile(path)
      .then(text => {
        tab.content = text;
        if (state.activeTabId === tab.id) {
          renderEditorForActiveTab();
          if (lineNo && lineNo > 0) _scrollEditorToLine(lineNo);
        }
      })
      .catch(err => showToast(`Open failed: ${err.message || err.code}`));

    // Refresh the backlink count for the newly-active file (EH-0019).
    updateBacklinkCount();
    renderPropertiesPanel();
  }
}

// Scroll the editor body to the given 1-based line number.
// Works by counting text-node newlines in the contenteditable body; when the
// target line's text node is found it is scrolled into view.
function _scrollEditorToLine(lineNo) {
  const body = $('editor-body');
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
async function saveActiveTab(tabId) {
  const tab = state.tabs.find(t => t.id === tabId);
  if (!tab || tab.path == null || !tab.dirty) return;
  const snapshot = tab.content; // body may keep changing while the write is in flight
  try {
    await api.writeFile(tab.path, snapshot);
    // Only clear dirty if no newer edits arrived; otherwise a later debounce saves them.
    if (tab.content === snapshot) {
      tab.dirty = false;
      renderTabs();
      if (state.activeTabId === tab.id) {
        $('active-file-title').textContent = tab.title;
      }
    }
  } catch (err) {
    // Keep dirty=true so the next debounce retries; surface the failure.
    showToast(`Save failed: ${err.message || err.code}`);
  }
}

// ── Left panel toggle ────────────────────────────────────
function setLeftPanel(open) {
  state.leftPanelOpen = open;
  $('left-panel').classList.toggle('collapsed', !open);
  const collapseBtn = $('ribbon-collapse-btn');
  if (collapseBtn) collapseBtn.classList.toggle('sidebar-closed', !open);
}

// ── Render editor area for active tab ───────────────────
function renderEditorForActiveTab() {
  const tab = state.tabs.find(t => t.id === state.activeTabId);
  if (!tab) return;

  const editorContent = $('editor-content');
  const viewGraph    = $('view-graph');
  const viewCanvas   = $('view-canvas');
  const tabTitleBar  = document.querySelector('.tab-title-bar');

  // Hide all special views first
  editorContent?.classList.remove('hidden');
  viewGraph?.classList.add('hidden');
  viewCanvas?.classList.add('hidden');

  if (tab.type === 'graph') {
    editorContent?.classList.add('hidden');
    unmountEditor(); // graph view owns the area
    viewGraph?.classList.remove('hidden');
    if (tabTitleBar) tabTitleBar.querySelector('#active-file-title').textContent = 'Graph view';
    // Start graph animation
    setTimeout(drawGraph, 50);
  } else if (tab.type === 'canvas') {
    editorContent?.classList.add('hidden');
    unmountEditor(); // canvas view owns the area
    viewCanvas?.classList.remove('hidden');
    if (tabTitleBar) $('active-file-title').textContent = tab.title;
    // Stop graph animation
    if (graphAnimFrame) { cancelAnimationFrame(graphAnimFrame); graphAnimFrame = null; }
  } else {
    // Normal markdown or empty tab
    if (tab.type === 'empty') {
      $('active-file-title').textContent = 'New tab';
      document.querySelector('.inline-title').textContent = '';
      _exitReadingView();
      unmountEditor();
    } else {
      $('active-file-title').textContent = tab.title + (tab.dirty ? ' •' : '');
      document.querySelector('.inline-title').textContent = tab.title;
      if (tab.readingView && tab.path != null) {
        _showReadingView(tab);
      } else {
        _exitReadingView();
        // Vault-backed tab: mount the CM6 editor with the tab's markdown.
        // Pathless tabs (e.g. Welcome) keep their seeded HTML untouched.
        if (tab.path != null) {
          mountEditor(tab.content || '');
          // Apply per-tab vim setting if present.
          if (editorHandle && tab.vim != null) {
            editorHandle.reconfigure({ vim: tab.vim });
          }
          updateWordCount();
        } else {
          // Pathless tab has no CM6 editor; clear any stale handle.
          unmountEditor();
        }
      }
      // Refresh backlinks for the now-active file (no-op for non-vault tabs).
      updateBacklinkCount();
      renderPropertiesPanel();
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

function renderTabs() {
  const bar = $('tab-bar');
  $$('.tab').forEach(t => t.remove());
  const newTabBtn = bar.querySelector('.tab-new');

  state.tabs.forEach(tab => {
    const isActive = tab.id === state.activeTabId;
    const el = document.createElement('div');
    el.className = 'tab' + (isActive ? ' tab-active' : '');
    el.dataset.tab = tab.id;
    const icon = TAB_ICONS[tab.icon] || TAB_ICONS.md;
    el.innerHTML = `
      ${icon}<span class="tab-title">${tab.title}${tab.dirty ? ' •' : ''}</span>
      ${isActive ? '<button class="tab-close" title="Close tab">×</button>' : ''}
    `;
    bar.insertBefore(el, newTabBtn);
  });
}

// ── Word count ────────────────────────────────────────────
// Counts from the CM6 doc when the editor is mounted, else from the body text.
function updateWordCount() {
  let text;
  if (editorHandle) {
    text = editorHandle.getDoc();
  } else {
    const body = $('editor-body');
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
  const tab = state.tabs.find(t => t.id === state.activeTabId);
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
// Renders the active vault-backed file's frontmatter (key/value rows) and tag
// chips into #properties-panel, read from the metadata cache via
// api.getFileMetadata(). This is the single source of truth shared with
// backlinks and the graph view, so the panel never re-parses frontmatter.
// Hidden entirely for non-vault / special / empty tabs and in headless tests.
function renderPropertiesPanel() {
  const panel = $('properties-panel');
  if (!panel) return;
  const tab = state.tabs.find(t => t.id === state.activeTabId);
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
function _showReadingView(tab) {
  const editorBody = $('editor-body');
  if (editorBody) editorBody.classList.add('hidden');
  // Reading view renders HTML, not an editable editor — tear down CM6.
  unmountEditor();

  let rv = $('reading-view-body');
  if (!rv) {
    rv = document.createElement('div');
    rv.id = 'reading-view-body';
    rv.className = 'reading-view-body';
    const editorContent = $('editor-content');
    if (editorContent) editorContent.appendChild(rv);
  }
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
      // Only inject if this tab is still the active reading tab.
      const activeTab = state.tabs.find(t => t.id === state.activeTabId);
      if (activeTab && activeTab.id === tab.id && activeTab.readingView) {
        rv.innerHTML = html;
      }
    })
    .catch(err => {
      rv.innerHTML = `<p class="reading-view-error">Render failed: ${_escapeHtml(String(err.message || err.code))}</p>`;
    });
}

// Restore the normal editable editor body; hide/remove the reading-view overlay.
function _exitReadingView() {
  const editorBody = $('editor-body');
  if (editorBody) editorBody.classList.remove('hidden');

  const rv = $('reading-view-body');
  if (rv) rv.classList.add('hidden');
}

// Toggle reading view for the active tab and re-render. Called by the
// 'Toggle reading view' command (⌘E) in actions.js.
function toggleReadingView() {
  const tab = state.tabs.find(t => t.id === state.activeTabId);
  if (!tab || tab.type === 'graph' || tab.type === 'canvas' || tab.type === 'empty') return;
  if (tab.path == null) return; // pathless tabs (e.g. Welcome) are not vault files

  tab.readingView = !tab.readingView;
  // Invalidate cached HTML so edits since last toggle are picked up.
  if (tab.readingView) tab._renderedHtml = null;
  renderEditorForActiveTab();
}
