/* ═══════════════════════════════════════════════════════
   JASPER UI — view_mounts.js
   Built-in view registrations and tab icon mappings.
   ═══════════════════════════════════════════════════════ */

'use strict';

const TAB_ICONS = {
  graph:  `<svg class="tab-icon" viewBox="0 0 24 24"><circle cx="12" cy="5" r="2"/><circle cx="5" cy="19" r="2"/><circle cx="19" cy="19" r="2"/><line x1="12" y1="7" x2="5" y2="17"/><line x1="12" y1="7" x2="19" y2="17"/></svg>`,
  canvas: `<svg class="tab-icon" viewBox="0 0 24 24"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`,
  md:     `<svg class="tab-icon" viewBox="0 0 24 24"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`,
  base:   `<svg class="tab-icon" viewBox="0 0 24 24"><rect x="3" y="3" width="18" height="18" rx="2"/><line x1="3" y1="9" x2="21" y2="9"/><line x1="3" y1="15" x2="21" y2="15"/><line x1="9" y1="9" x2="9" y2="21"/></svg>`,
};

// ── Built-in view registrations (EH-0003) ────────────────
// Registers the pre-existing graph/canvas/md/empty behaviors through the
// registry defined in view_registry.js, so renderEditorForActiveTab()'s
// dispatch has a real table to look up instead of falling through to
// nothing. Pure move of the old if/else bodies — no behavior change.
registerView('graph', {
  mount(leafId, tab) {
    const viewGraph     = _leafEl(leafId, 'view-graph');
    const editorContent = _leafEl(leafId, 'editor-content');
    const titleEl       = _leafEl(leafId, 'active-file-title');
    const graphLoading  = _leafEl(leafId, 'graph-loading');
    editorContent?.classList.add('hidden');
    unmountEditor(leafId); // graph view owns the area
    viewGraph?.classList.remove('hidden');
    if (titleEl) titleEl.textContent = tab.center ? tab.title : I18n.t('view.graph_title');
    // Show a loading overlay over the canvas until drawGraph's async
    // edge/tag fetch resolves and real nodes are drawn (EH-0014, mirrors
    // canvas-loading) — graph.js hides it once _renderGraph runs, so a
    // still-fetching graph doesn't read identically to an empty vault.
    graphLoading?.classList.remove('hidden');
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
    // The leaf's canvas state still holds the PREVIOUS canvas tab's model.
    // Save it and drop it before this tab loads, or its pending save would
    // serialize this tab's model into the previous file.
    const prev = typeof _canvasStateFor === 'function' ? _canvasStateFor(leafId) : null;
    if (prev && prev.tabId !== tab.id && typeof disposeCanvasLeaf === 'function') disposeCanvasLeaf(leafId);
    else if (typeof _keepLiveCanvasText === 'function') _keepLiveCanvasText(leafId, tab);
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
// JSON) rather than "nothing here yet". While content isn't cached yet (the
// api.readFile branch below), canvas-loading is shown instead of
// canvas-empty so a still-loading canvas is visibly distinct from a
// genuinely-empty one (EH-0014) — otherwise "nothing rendered yet" and
// "nothing here" look identical.
function _loadCanvasTab(leafId, tab) {
  const render = () => {
    // Re-resolve the leaf/active tab: the async api.readFile below can
    // resolve after the user switched tabs/leaves or closed this one.
    const leaf = findNodeById(state.workspace.root, leafId);
    const activeTab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    if (!activeTab || activeTab.id !== tab.id || activeTab.type !== 'canvas') return;

    const canvasEl      = _leafEl(leafId, 'canvas-scene');
    const canvasEmpty   = _leafEl(leafId, 'canvas-empty');
    const canvasLoading = _leafEl(leafId, 'canvas-loading');
    const container     = _leafEl(leafId, 'view-canvas');

    canvasLoading?.classList.add('hidden');

    let model = { nodes: [], edges: [] };
    const text = tab.content || '';
    if (text.trim().length > 0) {
      try {
        model = parseCanvasFile(text);
        // Repaired outside the app since it failed to load: saves are safe again.
        canvasLoadFailedTabs.delete(tab.id);
      } catch (err) {
        canvasLoadFailedTabs.add(tab.id);
        showToast(I18n.t('toast.canvas_parse_failed', { reason: err.message }));
      }
    }

    const empty = model.nodes.length === 0;
    canvasEmpty?.classList.toggle('hidden', !empty);
    canvasEl?.classList.toggle('hidden', empty);
    if (!empty) mountCanvasScene(leafId, canvasEl, container, model, { fitView: true, filePath: tab.path, tabId: tab.id });
  };

  if (tab.content != null) { render(); return; }
  if (!tab.path) { render(); return; }

  // Content isn't cached yet: the api.readFile round-trip below is async, so
  // show the loading placeholder (hiding empty/scene) until it resolves.
  _leafEl(leafId, 'canvas-empty')?.classList.add('hidden');
  _leafEl(leafId, 'canvas-scene')?.classList.add('hidden');
  _leafEl(leafId, 'canvas-loading')?.classList.remove('hidden');

  api.readFile(tab.path)
    .then(text => { tab.content = text; render(); })
    .catch(err => {
      // Unreadable is not the same as empty: block saves so the next edit
      // cannot overwrite a file that may still hold content.
      canvasLoadFailedTabs.add(tab.id);
      tab.content = '';
      showToast(I18n.t('toast.open_failed', { reason: err.message || err.code }));
      render();
    });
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
    disposeCanvasLeaf(leafId, true);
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
    { action: 'open-daily-note',     label: I18n.t('ribbon.open_daily_note'), sc: '' },
    { action: 'create-base',         label: I18n.t('empty_tab.new_base'),    sc: '' },
    { action: 'create-canvas',       label: I18n.t('empty_tab.new_canvas'),  sc: '' },
    { action: 'close-tab',           label: I18n.t('empty_tab.close'),       sc: chord('W') },
  ];
  const actionsHtml = rows.map(r =>
    `<button class="empty-tab-action" data-action="${r.action}">` +
    `<span class="empty-tab-action-label">${_escapeHtml(r.label)}</span>` +
    `${r.sc ? `<kbd class="empty-tab-shortcut">${_escapeHtml(r.sc)}</kbd>` : ''}` +
    `</button>`
  ).join('');

  const recentFiles = (typeof VAULT !== 'undefined' && Array.isArray(VAULT))
    ? VAULT.filter(n => n.type === 'file' && n.rel_path).slice(0, 4)
    : [];
  let recentHtml = '';
  if (recentFiles.length) {
    const recentLabel = I18n.t('empty_tab.recent_notes');
    const titleLabel = (recentLabel && recentLabel !== 'empty_tab.recent_notes') ? recentLabel : 'Recent notes';
    recentHtml = `<div class="empty-tab-recent">` +
      `<div class="empty-tab-recent-label">${_escapeHtml(titleLabel)}</div>` +
      recentFiles.map(f => {
        const name = f.name.replace(/\.(md|canvas|base)$/i, '');
        const slash = f.rel_path.lastIndexOf('/');
        const dir = slash > 0 ? f.rel_path.slice(0, slash) : '';
        return `<button class="empty-tab-recent-btn" data-action="open-recent-note" data-file="${_escapeHtml(f.name)}" data-path="${_escapeHtml(f.rel_path)}">` +
          `<span class="empty-tab-recent-name">${_escapeHtml(name)}</span>` +
          `${dir ? `<span class="empty-tab-recent-dir">${_escapeHtml(dir)}</span>` : ''}` +
          `</button>`;
      }).join('') +
      `</div>`;
  }
  return `<div class="empty-tab-header"><div class="empty-tab-title">Jasper</div></div>${actionsHtml}${recentHtml}`;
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

// Read a tab that has no text yet, then mount it if it is still showing. A
// failed read leaves content null, so no editor mounts and nothing can save.
function _loadMarkdownTab(leafId, tab) {
  if (tab._loading) return;
  tab._loading = api.readFile(tab.path)
    .then(text => {
      if (tab.content == null) tab.content = text;
      tab._loading = null;
      const leaf = findNodeById(state.workspace.root, leafId);
      if (leaf?.activeTabId === tab.id && tab.type === 'md') {
        renderEditorForActiveTab(leafId);
        return window._offerNoteToPlugins?.(leafId, tab.path);
      }
    })
    .catch(err => {
      tab._loading = null;
      showToast(I18n.t('toast.open_failed', { reason: err.message || err.code }));
    });
}

registerView('md', {
  mount(leafId, tab) {
    const titleEl       = _leafEl(leafId, 'active-file-title');
    const inlineTitleEl = _leafEl(leafId, 'inline-title');
    const isFocused = leafId === state.workspace.activeLeafId;
    let displayTitle = tab.title;
    // Only the built-in tabs: a real Welcome.md shown under a translated name
    // was renamed to it by a click into its title and out again.
    if (tab.path != null) {
      // its own name
    } else if (tab.title === 'New tab') {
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
      if (tab.path != null && tab.content === null) {
        // Save the previous tab's edit first: the save timer belongs to the
        // pane, so typing in this tab would replace it.
        flushPendingSave(leafId);
        editorHandles.get(leafId)?.destroy();
        editorHandles.delete(leafId);
        _loadMarkdownTab(leafId, tab);
      } else if (tab.path != null) {
        const handle = mountEditor(leafId, tab.content);
        // Apply per-tab vim setting if present.
        if (handle && tab.vim != null) {
          handle.reconfigure({ vim: tab.vim });
        }
        // Editing view (live preview) vs Source mode (actions_extra.js).
        if (typeof _applySourceMode === 'function') _applySourceMode(leafId, tab, handle);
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

// ── Attachments ──────────────────────────────────────────
const _ATTACHMENT_KINDS = [
  ['img', /\.(png|jpe?g|gif|webp|svg|bmp|ico|avif)$/i],
  ['audio', /\.(mp3|wav|m4a|ogg|flac)$/i],
  ['video', /\.(mp4|webm|mov|ogv)$/i],
  ['pdf', /\.pdf$/i],
];

function _attachmentKind(path) {
  const hit = _ATTACHMENT_KINDS.find(([, re]) => re.test(path));
  return hit ? hit[0] : null;
}

// Shares the reading view's container, so media URLs, the image lightbox and
// the PDF post-processor work as they do for embeds.
registerView('attachment', {
  async mount(leafId, tab) {
    const titleEl = _leafEl(leafId, 'active-file-title');
    if (titleEl) titleEl.textContent = tab.title;
    unmountEditor(leafId);
    _leafEl(leafId, 'editor-body')?.classList.add('hidden');
    const editorContent = _leafEl(leafId, 'editor-content');
    // Hides the inline title (and properties): it still held the previous
    // note's name. views.js's mount prologue removes the class again.
    editorContent?.classList.add('has-attachment');
    const inlineTitleEl = _leafEl(leafId, 'inline-title');
    if (inlineTitleEl) inlineTitleEl.textContent = tab.title;
    let rv = editorContent?.querySelector('.reading-view-body');
    if (!rv && editorContent) {
      rv = document.createElement('div');
      rv.className = 'reading-view-body';
      editorContent.appendChild(rv);
    }
    if (rv) {
      rv.classList.remove('hidden');
      rv.removeAttribute('dir');
      const kind = _attachmentKind(tab.path || '');
      // A PDF starts as an <img>: the post-processor swaps in its first page.
      const el = document.createElement(kind === 'audio' || kind === 'video' ? kind : 'img');
      if (kind === 'audio' || kind === 'video') el.controls = true;
      el.setAttribute('src', tab.path);
      el.setAttribute('alt', tab.title);
      el.className = 'attachment-preview';
      rv.replaceChildren(el);
      _finishTextViewMount(leafId, leafId === state.workspace.activeLeafId);
      await _rewriteMediaSrcs(rv);
      if (rv.isConnected) await runPostProcessors(rv, tab.path);
    }
  },
  icon: TAB_ICONS.md,
});
