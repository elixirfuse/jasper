/* ═══════════════════════════════════════════════════════
   JASPER UI — editor_ui.js
   CodeMirror 6 editor handles, vim keymaps, selection actions,
   and file save debouncing.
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
  // A full workspace rebuild (renderWorkspaceTree: mount.innerHTML='' + reclone)
  // detaches the cached CM6 view.dom from the live host, so reusing it would
  // setDoc into an orphaned node and leave the visible pane blank. Only reuse
  // when the view is still connected to THIS host; otherwise destroy + recreate.
  const leaf = typeof findNodeById === 'function' && state.workspace
    ? findNodeById(state.workspace.root, leafId)
    : null;
  const activeTab = leaf && leaf.tabs ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  const tabId = activeTab ? activeTab.id : null;
  // The editor stores LF. Compared raw, a CRLF note never equals what is on
  // screen, and each re-render reloaded it (caret and undo gone).
  const text = String(docText || '').replace(/\r\n?/g, '\n');

  let handle = editorHandles.get(leafId);
  if (handle && host.contains(handle._view().dom)) {
    if (typeof closeSlashCommands === 'function') closeSlashCommands();
    // Re-render of the note already on screen: leave cursor and undo alone.
    if (handle._tabId === tabId && handle.getDoc() === text) return handle;
    // The pending save belongs to the tab being left; write it before its
    // timer can be replaced by an edit in this one.
    flushPendingSave(leafId);
    // Showing a note is not an edit. setDoc here marked the note unsaved,
    // rewrote it with the same text, and let undo pull the previous note's
    // text into this one. loadDoc is missing only from a stale bundle or a
    // test stub.
    try {
      if (typeof handle.loadDoc === 'function') handle.loadDoc(text);
      else handle.setDoc(text);
      handle._tabId = tabId;
      return handle;
    } catch (err) {
      // Never leave the previous note's text up under this tab, where the next
      // key would save it: fall through to a new editor.
      console.error('[editor] could not load the note into the open editor', err);
    }
  }
  if (handle) {
    handle.destroy();
    editorHandles.delete(leafId);
  }

  const initialMode = (activeTab && typeof _tabIsSourceMode === 'function' && _tabIsSourceMode(activeTab))
    ? 'source'
    : 'live';

  handle = CM.create(host, {
    initialDoc: text,
    mode: initialMode,
    vim: state.vimMode,
    slashSuggest: typeof createSlashSuggestHooks === 'function' ? createSlashSuggestHooks(leafId) : null,
    onChange: (doc) => onEditorDocChange(leafId, doc),
    onLinkClick: (href, opts) => onEditorLinkClick(href, opts),
    onTagClick: (tag) => {
      if (typeof _runVaultSearch === 'function') _runVaultSearch('tag:#' + tag);
    },
    onExternalLinkClick: (href) => {
      if (typeof href !== 'string' || !href) return;
      if (/^https?:\/\//i.test(href)) {
        onEditorLinkClick(href);
        return;
      }
      const a = document.createElement('a');
      a.href = href;
      a.rel = 'noopener noreferrer';
      a.click();
    },
    parseLivePreview: (window.__TAURI__ && typeof api !== 'undefined' && typeof api.parseLivePreview === 'function')
      ? (doc, rel) => api.parseLivePreview(doc, rel)
      : undefined,
    renderMarkdownFragment: (window.__TAURI__ && typeof api !== 'undefined' && typeof api.renderMarkdownFragment === 'function')
      ? (md, rel) => api.renderMarkdownFragment(md, rel)
      : undefined,
    // Note embeds (live-preview NoteEmbedWidget): render a vault note to HTML.
    renderMarkdown: (window.__TAURI__ && typeof api !== 'undefined' && typeof api.renderMarkdown === 'function')
      ? (rel, subpath) => api.renderMarkdown(rel, subpath)
      : undefined,
    getActivePath: () => {
      const curLeaf = typeof findNodeById === 'function' && state.workspace
        ? findNodeById(state.workspace.root, leafId)
        : null;
      const curTab = curLeaf && curLeaf.tabs ? curLeaf.tabs.find(t => t.id === curLeaf.activeTabId) : null;
      return curTab && curTab.path != null ? curTab.path : null;
    },
    // Settings > Editor > Properties in document. 'source' keeps the raw YAML
    // in the editor; otherwise the properties panel shows it and the editor
    // hides the frontmatter, as Obsidian does.
    getPropertiesDisplay: () => (state.vaultConfig && state.vaultConfig.properties_display) || 'visible',
    onPaste: (payload) => handleEditorPaste(leafId, payload),
    prefs: _editorPrefs(),
  });
  if (!host.dataset.pluginMenuBound) {
    host.dataset.pluginMenuBound = '1';
    _offerPasteAndDrop(host, leafId);
    host.addEventListener('contextmenu', (e) => {
      const ws = window.__pluginApp?.workspace;
      if (!ws || typeof Menu !== 'function') return;
      const hasListeners = Array.isArray(ws._listeners?.['editor-menu']) && ws._listeners['editor-menu'].length > 0;
      if (!hasListeners) return;
      const mdView = ws.getActiveViewOfType?.(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
      if (!mdView?.editor?.cm) return;
      const menu = new Menu();
      ws.trigger('editor-menu', menu, mdView.editor, mdView);
      if (menu._items.length > 0) {
        e.preventDefault();
        menu.showAtMouseEvent(e);
      }
    });
  }
  handle._tabId = tabId; // which tab this editor shows (see the reuse check above)
  editorHandles.set(leafId, handle);
  window._syncEditorMetaFields?.(leafId, handle);
  // Plugin extensions go in only now, when the editor knows its file and view:
  // a ViewPlugin reads editorInfoField.file in its constructor, and Dataview's
  // inline queries stayed raw until the caret moved when it was still null.
  const pluginExtensions = window.__pluginApp?.workspace?._editorExtensions?.slice() || [];
  if (pluginExtensions.length) {
    try {
      handle.reconfigure({ pluginExtensions });
    } catch (err) {
      console.error('[plugins] editor extensions failed to load', err);
    }
  }
  return handle;
}

// Plugins get a paste or a drop before the editor does (Obsidian's
// `editor-paste` and `editor-drop`). One that calls preventDefault() has dealt
// with it: Jasper's own handling must not add the text a second time.
function _offerPasteAndDrop(host, leafId) {
  for (const type of ['paste', 'drop']) {
    host.addEventListener(type, (e) => {
      const ws = window.__pluginApp?.workspace;
      if (e.defaultPrevented || !ws?._listeners?.[`editor-${type}`]?.length) return;
      const view = window._getRootLeafById?.(leafId)?.view;
      if (!view?.editor?.cm) return;
      ws.trigger(`editor-${type}`, e, view.editor, view);
      if (e.defaultPrevented) e.stopPropagation();
    }, true);
  }
}

window._reconfigurePluginEditorExtensions = function _reconfigurePluginEditorExtensions(exts) {
  const list = Array.isArray(exts) ? exts : [];
  editorHandles.forEach((handle, leafId) => {
    if (handle && typeof handle.reconfigure === 'function') {
      try {
        // The note restored at launch mounts before the plugin app exists, so
        // its file and Live Preview state were never set (see mountEditor).
        window._syncEditorMetaFields?.(leafId, handle);
        handle.reconfigure({ pluginExtensions: list });
      } catch (err) {
        console.warn('[plugins] editor extension reconfigure failed', err);
      }
    }
  });
};

// A plugin code-block processor was registered or removed: rebuild the
// Live Preview block widgets of every open editor (the doc did not change,
// so the block field would not rebuild on its own).
window._refreshLivePreviewPluginBlocks = function _refreshLivePreviewPluginBlocks() {
  const effect = window.JasperEditor?.refreshPluginBlocksEffect;
  if (!effect) return;
  editorHandles.forEach((handle) => {
    const view = handle && typeof handle._view === 'function' ? handle._view() : null;
    if (!view) return;
    try { view.dispatch({ effects: effect.of(null) }); } catch (err) {
      console.warn('[plugins] live preview refresh failed', err);
    }
  });
};

// Vault-config keys that drive the CM6 prefs compartment (cm-editor.js
// prefsExtensions). Missing keys fall back to the bundle's DEFAULT_PREFS.
const EDITOR_PREF_KEYS = [
  'show_line_numbers', 'fold_heading', 'fold_indent', 'show_indentation_guides',
  'spellcheck', 'auto_pair_brackets', 'smart_indent_lists',
  'paste_html_to_markdown', 'readable_line_length', 'indent_with_tabs', 'rtl_content',
];
function _editorPrefs() {
  const cfg = (typeof state !== 'undefined' && state.vaultConfig) || {};
  const prefs = {};
  for (const k of EDITOR_PREF_KEYS) {
    if (typeof cfg[k] === 'boolean') prefs[k] = cfg[k];
  }
  return prefs;
}

// Push the current vault prefs into every live editor (settings toggle or
// config hot-reload). Handles whose reconfigure predates prefs are skipped.
function applyEditorPrefs() {
  const prefs = _editorPrefs();
  editorHandles.forEach((handle) => {
    if (handle && typeof handle.reconfigure === 'function') handle.reconfigure({ prefs });
  });
}

// Does a file other than `rel` have the name `base`?
function _nameIsTaken(base, rel) {
  const lower = base.toLowerCase();
  return typeof VAULT !== 'undefined' && VAULT.some(n =>
    n.type === 'file' && n.rel_path !== rel && String(n.name).toLowerCase() === lower);
}

// Build an internal link to vault file `targetRel` from note `sourceRel`,
// honoring Settings > Files and links:
//   use_wikilinks (default on): [[x]] vs [](x)
//   new_link_format: shortest (basename unless another file shares it),
//                    relative (from the source note's folder), absolute.
// Wikilinks drop a note's .md (Obsidian style); markdown links keep it and
// percent-encode spaces so the URL parses.
function formatInternalLink(targetRel, sourceRel, opts) {
  const cfg = (typeof state !== 'undefined' && state.vaultConfig) || {};
  const embed = !!(opts && opts.embed);
  const wiki = cfg.use_wikilinks !== false;
  const fmt = cfg.new_link_format || 'shortest';
  const base = _basenameOf(targetRel);
  let path;
  if (fmt === 'absolute') {
    path = targetRel;
  } else if (fmt === 'relative') {
    const from = sourceRel && sourceRel.includes('/') ? sourceRel.split('/').slice(0, -1) : [];
    const to = targetRel.split('/');
    let i = 0;
    while (i < from.length && i < to.length - 1 && from[i] === to[i]) i++;
    path = [...Array(from.length - i).fill('..'), ...to.slice(i)].join('/');
    // A bare name is looked for in the whole vault, and a file of that name
    // closer to the root would win over the one beside this note.
    if (!path.includes('/') && _nameIsTaken(base, targetRel)) path = './' + path;
  } else {
    path = _nameIsTaken(base, targetRel) ? targetRel : base;
  }
  if (wiki) {
    const shown = /\.md$/i.test(path) ? path.slice(0, -3) : path;
    return `${embed ? '!' : ''}[[${shown}]]`;
  }
  const label = /\.md$/i.test(base) ? base.slice(0, -3) : base;
  const url = path.split('/').map(encodeURIComponent).join('/');
  return `${embed ? '!' : ''}[${embed ? '' : label}](${url})`;
}

// Immediately flush every pending debounced editor write, cancelling all
// per-leaf timers. Unlike the vault-config/hotkey/workspace flushes, editor
// saves have no timer→payload map — the timeout closes over its own (tab,leaf).
// So walk the live workspace and save EVERY dirty file tab, not just each
// leaf's active one: a user can edit tab A then switch to tab B within the
// 500ms debounce window; A stays dirty with a live timer, and clearing the
// timer here (above) without saving A would silently drop that edit. Canvas
// tabs are saved by flushAllCanvasSavesNow; skip them so we don't writeFile
// their JSON through the markdown path. saveActiveTab no-ops on clean tabs.
// Called on app quit / vault switch. Returns a promise resolving when all
// in-flight writes settle.
function flushEditorSavesNow() {
  editorSaveTimers.forEach(t => clearTimeout(t));
  editorSaveTimers.clear();
  if (!window.__TAURI__) return Promise.resolve();
  const saves = [];
  const walk = (node) => {
    if (!node) return;
    if (node.tabs) {
      for (const t of node.tabs) {
        if (t.dirty && t.path && t.type !== 'canvas') saves.push(saveActiveTab(t.id, node.id));
      }
    }
    if (node.children) node.children.forEach(walk);
  };
  walk(state.workspace && state.workspace.root);
  return Promise.all(saves);
}

// Tear down `leafId`'s CM6 editor (called when leaving edit mode for reading/graph).
// Returns the promise of the save it started, for a caller that reads the file next.
function unmountEditor(leafId) {
  if (typeof closeSlashCommands === 'function') closeSlashCommands();
  const saved = flushPendingSave(leafId); // don't lose a sub-500ms edit when leaving edit mode
  const handle = editorHandles.get(leafId);
  if (handle) {
    handle.destroy();
    editorHandles.delete(leafId);
  }
  return saved;
}

// Fire any pending debounced save for `leafId` immediately. Called before a tab
// is closed or an editor unmounts — otherwise the queued setTimeout fires after
// the tab is gone, saveActiveTab finds no tab, and the last ~500ms of edits are
// dropped silently. A tab switch sets activeTabId before the old editor
// unmounts, so the timer's tab may no longer be the active one: save every
// unsaved note in the leaf, not only the active tab. Returns a promise that
// settles with those saves.
function flushPendingSave(leafId) {
  const t = editorSaveTimers.get(leafId);
  if (!t) return Promise.resolve();
  clearTimeout(t);
  editorSaveTimers.delete(leafId);
  const leaf = findNodeById(state.workspace.root, leafId);
  if (!leaf) return Promise.resolve();
  const saves = [];
  for (const tab of leaf.tabs) {
    const unsavedNote = tab.type === 'md' && tab.dirty && typeof tab.content === 'string';
    if (tab.id === leaf.activeTabId || unsavedNote) saves.push(saveActiveTab(tab.id, leafId));
  }
  return Promise.all(saves);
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

// Wrap (or unwrap) the CM6 selection with a marker pair (EH-0016 ⌘B/⌘I bold/
// italic). If the selection already has the marker on both sides, it is removed
// (toggle off). Operates through the live editor handle's CM6 view dispatch; a
// no-op when no editor is mounted (e.g. reading/graph view). `targetView`
// names a specific CM6 view (the plugin Editor shim's own editor, which need
// not be the active leaf's); omitted, it is the active leaf's editor.
function wrapSelection(marker, targetView) {
  let view = targetView;
  if (!view) {
    const handle = getEditorHandle(_activeLeaf().id);
    if (!handle) return;
    view = handle._view && handle._view();
  }
  if (!view) return;
  const editorState = view.state;
  // Prefer the named EditorSelection factory exported from the CM6 bundle;
  // fall back to reaching through the live selection's constructor if an older
  // bundle / headless stub doesn't expose it.
  const ES = (window.JasperEditor && window.JasperEditor.EditorSelection) || editorState.selection.constructor;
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
        ? ES.range(newFrom + marker.length, newTo - marker.length)
        : ES.range(newFrom, newFrom);
      return { changes: { from: newFrom, to: newTo, insert }, range: sel };
    }
    // Wrap: insert marker pair around the selection (or at the cursor for an
    // empty selection, leaving the cursor between the markers).
    const insert = marker + selText + marker;
    const sel = hasSel
      ? ES.range(from + marker.length, to + marker.length)
      : ES.range(from + marker.length, from + marker.length);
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
// The delay restarts on every key, so steady typing alone would never save.
const EDITOR_SAVE_MAX_WAIT = 2000;
// `leafId` identifies which pane's CM6 instance fired the change (threaded
// through from mountEditor's onChange closure).
function onEditorDocChange(leafId, doc) {
  const leaf = findNodeById(state.workspace.root, leafId);
  const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
  if (tab) {
    // What the file holds as this edit begins (see external_conflict.js).
    if (!tab.dirty) tab._diskText = tab.content;
    tab.content = doc;
    tab._version = (tab._version || 0) + 1;
  }
  updateWordCountFromDoc(doc);
  if (typeof scheduleSidebarViewsRefresh === 'function') scheduleSidebarViewsRefresh();
  if (window.__pluginApp?.workspace && leafId === _activeLeaf()?.id) {
    const mdView = window.__pluginApp.workspace.getActiveViewOfType?.(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
    if (mdView?.editor?.cm) {
      window.__pluginApp.workspace.trigger('editor-change', mdView.editor, mdView);
      // The unsaved text, for views that follow a note while it is typed in.
      if (mdView.file) window.__pluginApp.workspace.trigger('quick-preview', mdView.file, doc);
    }
  }
  if (typeof window._triggerEditorSuggests === 'function') {
    window._triggerEditorSuggests(leafId);
  }
  if (!tab || tab.path == null) return; // only vault-backed files persist
  if (!tab.dirty) {
    tab.dirty = true;
    renderTabs(leafId);
    const titleEl = _leafEl(leafId, 'active-file-title');
    if (titleEl) titleEl.textContent = tab.title + ' •';
  }
  clearTimeout(editorSaveTimers.get(leafId));
  editorSaveTimers.set(leafId, setTimeout(() => saveActiveTab(tab.id, leafId), _saveDelay(tab)));
}

// Milliseconds until the next save of an edited tab (or plugin view). `_saveBy`
// is set by the first edit after a save and cleared by the save itself.
function _saveDelay(target) {
  const now = Date.now();
  if (!target._saveBy) target._saveBy = now + EDITOR_SAVE_MAX_WAIT;
  return Math.max(0, Math.min(EDITOR_SAVE_DELAY, target._saveBy - now));
}

// Click an internal link in the editor: route through openFileInEditor.
// Resolution goes through the backend (api.resolveWikilink), the same
// cache-backed resolver that feeds backlinks/graph — so a clicked link opens
// exactly what the backend thinks it points at (strips #heading/^block/|alias,
// honors exact rel-path, single source of truth). The local stem scan is a
// fallback ONLY for headless (no Tauri) or a transient IPC failure; when the
// backend authoritatively returns null (no match), we respect that and no-op
// rather than second-guessing it with the weaker scan.
// `opts.markdown`: `href` is the decoded path of a [text](path) link, which
// looks in the note's own folder first.
async function onEditorLinkClick(href, opts) {
  const target = href;
  if (/^https?:\/\//i.test(target)) {
    if (typeof isWebViewerEnabled === 'function' && isWebViewerEnabled()
      && (!state.vaultConfig || state.vaultConfig.webviewer_open_external_urls !== false)
      && typeof openUrlInWebViewer === 'function') {
      openUrlInWebViewer(target, { newTab: true });
      return;
    }
    if (window.__TAURI__ && typeof api.webviewerOpenExternal === 'function') {
      api.webviewerOpenExternal(target).catch(() => {});
    }
    return;
  }
  const hash = target.indexOf('#');
  const base = hash === -1 ? target : target.slice(0, hash);
  const subpath = hash === -1 ? '' : target.slice(hash + 1);
  let rel;
  if (!base && subpath) {
    rel = _activeTab()?.path ?? null; // [[#Heading]]: the current note
  } else if (window.__TAURI__) {
    try {
      rel = await api.resolveWikilink(base, _activeTab()?.path, opts?.markdown); // null = backend found no match
    } catch (_) {
      rel = _resolveWikilinkLocal(base); // IPC failed: degrade, don't drop the click
    }
  } else {
    rel = _resolveWikilinkLocal(base); // headless
  }
  if (rel == null) return;
  let line = null;
  if (subpath) {
    const open = _activeTab();
    let text = open?.path === rel ? open.content : null;
    if (!text) {
      try { text = await api.readFile(rel); } catch (_) { text = ''; }
    }
    line = _subpathLine(text, subpath);
  }
  openFileInEditor(displayName(rel), rel, line);
  // Reading view has no line numbers; reading_view.js scrolls after rendering.
  const tab = _activeTab();
  if (subpath && tab?.readingView && tab.path === rel) {
    tab._pendingSubpath = subpath;
    if (typeof _scrollReadingSubpath === 'function') _scrollReadingSubpath(tab, _activeLeaf().id);
  }
}

// 1-based line of a `#Heading` (last segment of `#A#B`) or `^block-id`
// subpath, or null when the note has no such target.
function _subpathLine(text, subpath) {
  const lines = String(text || '').split('\n');
  if (subpath.startsWith('^')) {
    const id = subpath.slice(1).trim().toLowerCase();
    const i = lines.findIndex(l => {
      const m = /(?:^|\s)\^([A-Za-z0-9-]+)\s*$/.exec(l);
      return !!m && m[1].toLowerCase() === id;
    });
    return i === -1 ? null : i + 1;
  }
  const want = _headingLinkKey(subpath.split('#').pop());
  const hit = typeof _parseOutline === 'function'
    ? _parseOutline(text || '').find(h => _headingLinkKey(h.text) === want)
    : null;
  return hit ? hit.line : null;
}

// Old linear stem scan over VAULT. Fallback resolver for the headless/no-Tauri
// path (and transient IPC failure). Weaker than the backend (no suffix strip,
// no exact-path match), which is exactly why it isn't used when the backend can
// answer.
function _resolveWikilinkLocal(target) {
  const file = VAULT.find(f => {
    const stem = f.name.replace(/\.(md|canvas)$/i, '');
    return stem.toLowerCase() === target.toLowerCase();
  });
  return file ? file.rel_path : null;
}

// Paste handler. The CM6 wrapper hands us two kinds of payloads:
//   - { kind: 'image', filename, bytes, view, notePath }  → write bytes to the vault
//     attachment store via api.createAttachment (resolving the folder per
//     `attachment_default_location`), then insert `![[filename]]` at the caret.
//   - { kind: 'html', ... }  → no-op here; the wrapper already converted the
//     HTML to Markdown and inserted it directly (synchronous paste contract).
//
// Image handling is async (blob read + IPC write). The wrapper has already
// preventDefault'd the DOM event by the time we're called, so the editor
// buffer is stable while we work; we only insert the wikilink after the write
// succeeds, so a failed write never leaves an orphan `![[…]]` pointing at a
// file that doesn't exist.
async function handleEditorPaste(leafId, payload) {
  if (!payload || payload.kind !== 'image') return;
  const { filename, bytes, view } = payload;

  // Guard oversize attachments before the IPC round-trip (the backend caps at
  // 100 MB too); a huge paste would otherwise buffer whole on both sides.
  if (bytes && bytes.length > 100 * 1024 * 1024) {
    showToast(I18n.t('toast.image_too_large'));
    return;
  }

  // The note the paste was made in, which the wrapper reads during the event:
  // the pane may have moved on to another tab while the clipboard was read.
  // resolveAttachmentPath's 'current' mode (sibling of the note) needs it too.
  const shownPath = () => {
    const leaf = findNodeById(state.workspace.root, leafId);
    const tab = leaf ? leaf.tabs.find(t => t.id === leaf.activeTabId) : null;
    return tab && tab.path != null ? tab.path : null;
  };
  const activeNotePath = payload.notePath !== undefined ? payload.notePath : shownPath();

  const rel = resolveAttachmentPath(filename, activeNotePath);

  // No subfolder pre-create needed: create_attachment now create_dir_all's the
  // (containment-checked) parent, so a nested `assets/images` subfolder works.

  let node;
  try {
    node = await api.createAttachment(rel, bytes);
  } catch (err) {
    showToast(I18n.t('toast.attachment_paste_failed', { reason: err.message || err.code }));
    return;
  }

  // Insert the embed at the current caret. `view` is the live CM6 EditorView
  // the wrapper passed in; dispatching a changeset here is the same pattern
  // wrapSelection() uses. The wikilink target is the bare basename (Obsidian
  // resolves embeds by basename), even though the on-disk path may be deeper.
  // Use the RETURNED node's rel_path, not the requested filename: the backend
  // auto-suffixes on a name clash (Pasted-…-2.png), so the embed must point at
  // the name that actually landed on disk, not the one we asked for.
  const justName = _basenameOf((node && node.rel_path) || rel);
  const insert = formatInternalLink((node && node.rel_path) || rel, activeNotePath, { embed: true });
  // The write above is async; the leaf's editor may have been torn down while
  // we waited (tab closed, reading-view toggle, workspace re-render). A CM6
  // view whose DOM is detached — or already destroyed — throws on dispatch or
  // writes into an orphaned node, so re-check liveness and swallow a late fail.
  // A live view is not enough: a tab switch puts another note into it.
  const live = view && view.dom && view.dom.isConnected && typeof view.dispatch === 'function'
    && shownPath() === activeNotePath;
  if (!live) {
    showToast(I18n.t('toast.attachment_saved_editor_closed', { name: justName }));
    return;
  }
  try {
    const sel = view.state.selection.main;
    view.dispatch({
      changes: { from: sel.from, to: sel.to, insert },
      selection: { anchor: sel.from + insert.length },
    });
  } catch (_e) {
    showToast(I18n.t('toast.attachment_saved_editor_closed', { name: justName }));
  }
}

// Scroll `leafId`'s editor to the given 1-based line number. CM6 virtualizes
// off-screen lines, so the old text-node walk found nothing for long docs;
// route through the CM handle's scrollToLine instead (search-result / backlink
// jump-to-line). No-op when no editor is mounted (reading/graph view).
// scrollToLine focuses that editor; `keepFocus` gives the focus back.
function _scrollEditorToLine(lineNo, leafId, keepFocus) {
  const handle = editorHandles.get(leafId);
  if (!handle || !handle.scrollToLine) return;
  const focused = document.activeElement;
  handle.scrollToLine(lineNo);
  if (keepFocus && document.activeElement !== focused) focused?.focus?.();
}

// The same note open in another pane keeps its own copy of the text, and the
// watcher echo of this write is suppressed, so that copy went stale: the next
// keystroke there saved the old text over this pane's edits. Hand the saved
// text to every other tab of the path; one with unsaved text of its own gets
// both edits, or the question. loadDoc is not an edit: no dirty, no save.
function _syncSiblingTabs(savedTab, text) {
  if (typeof getAllLeafIds !== 'function' || !state.workspace) return;
  for (const id of getAllLeafIds(state.workspace.root)) {
    const leaf = findNodeById(state.workspace.root, id);
    for (const t of (leaf && leaf.tabs) || []) {
      if (t === savedTab || t.path !== savedTab.path) continue;
      if (t.dirty && typeof mergeOwnWrite === 'function') mergeOwnWrite(leaf, t, text);
      if (t.dirty || t.content === text) continue;
      t.content = text;
      t._version = (t._version || 0) + 1;
      t._renderedHtml = null;
      if (leaf.activeTabId !== t.id) continue;
      if (window._loadIntoPluginView?.(id, t)) continue;
      const handle = editorHandles.get(id);
      if (handle && handle._tabId === t.id && typeof handle.loadDoc === 'function') handle.loadDoc(text);
      else if (!handle && typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(id);
    }
  }
}

// Debounced write target (EH-0006). Persists a real-file tab's raw text and
// clears its dirty flag. On failure the tab stays dirty and an error surfaces.
// Never re-injects the editor body — doing so mid-typing would reset the caret.
async function saveActiveTab(tabId, leafId) {
  const leaf = leafId ? findNodeById(state.workspace.root, leafId) : _activeLeaf();
  const tab = leaf ? leaf.tabs.find(t => t.id === tabId) : null;
  if (!tab || tab.path == null || !tab.dirty) return;
  delete tab._saveBy;
  // Mid vault switch the backend may already point at the new vault; a write
  // here would land the old vault's text there (see _prepareVaultSwitch).
  if (state.vaultSwitching) return;
  // A rename of this note is in flight: its path is about to change. Stay
  // dirty; _renameWithOpenTabs saves it to the new path afterwards.
  if (tab._renaming) return;
  if (tab._conflict) return; // the user has yet to pick a version
  // A canvas's newest state is its live model, not tab.content.
  if (tab.type === 'canvas' && typeof saveActiveCanvasTab === 'function') return saveActiveCanvasTab(tab.id, leaf.id);
  // A plugin's text view has the newest text, not tab.content. With the view
  // gone (its save failed on the way out) tab.content is what is left.
  const view = window._pluginTextView?.(leaf.id, tab);
  if (view) { try { await view.save(); } catch (_) { /* told the user itself */ } return; }
  if (typeof tab.content !== 'string') return;
  const snapshot = tab.content; // body may keep changing while the write is in flight
  try {
    await api.writeFile(tab.path, snapshot, tab);
    if (typeof refreshCanvasFileEmbeds === 'function') refreshCanvasFileEmbeds(tab.path);
    if (window.__pluginApp?.metadataCache && tab.path.endsWith('.md')) {
      window.__pluginApp.metadataCache._indexLocal?.(tab.path, snapshot);
    }
    _syncSiblingTabs(tab, snapshot);
    // Only clear dirty if no newer edits arrived; otherwise a later debounce saves them.
    if (tab.content === snapshot) {
      tab._version = (tab._version || 0) + 1;
      tab.dirty = false;
      renderTabs(leaf.id);
      if (leaf.activeTabId === tab.id) {
        const titleEl = _leafEl(leaf.id, 'active-file-title');
        if (titleEl) titleEl.textContent = tab.title;
      }
    }
  } catch (err) {
    // Someone else wrote the file since these edits began: hold and ask.
    if (err.code === 'Changed') { await noteExternalChange(tab.path, [tab]); return; }
    // Keep dirty=true so the next debounce retries; surface the failure.
    showToast(I18n.t('toast.save_failed', { reason: err.message || err.code }));
  }
}
