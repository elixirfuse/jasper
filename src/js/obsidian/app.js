/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/app.js
   Part of the Obsidian API shim: Workspace, MetadataCache, FileManager,
   commands, statusBar, setting, viewRegistry, and App singleton.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Workspace / Ribbon ──────────────────────────────────────────────────

class WorkspaceRibbon {
  constructor(side) {
    this._side = side;
    this._items = [];
  }
  // Obsidian's item list. An item's id is `<plugin id>:<title>`; a plugin sets
  // `hidden` and calls onChange() (TaskNotes hides duplicate icons this way).
  // Session-only here: Jasper does not save ribbon visibility.
  get items() { return this._items; }
  onChange(_save) {
    for (const item of this._items) item.el.style.display = item.hidden ? 'none' : '';
  }
  // Editing Toolbar hides the whole strip while it is in full-screen focus.
  // Session-only. The right side has no strip in Jasper.
  get containerEl() { return this._side === 'left' ? document.getElementById('ribbon') : null; }
  hide() { this.containerEl?.style.setProperty('display', 'none'); }
  show() { this.containerEl?.style.removeProperty('display'); }
  addRibbonItemButton(pluginId, el) {
    el.dataset.pluginIcon = pluginId;
    const container = this._side === 'left'
      ? document.querySelector('#ribbon .ribbon-icons')
      : null;
    if (container) container.appendChild(el);
    const title = el.getAttribute('aria-label') || el.title || '';
    this._items.push({ pluginId, el, id: `${pluginId}:${title}`, title, icon: el.dataset.icon || '', buttonEl: el, hidden: false });
    return el;
  }
  removeRibbonItemButton(pluginId, el) {
    const idx = el
      ? this._items.findIndex(i => i.el === el)
      : this._items.findIndex(i => i.pluginId === pluginId);
    if (idx !== -1) {
      const item = this._items[idx];
      item.el.remove();
      this._items.splice(idx, 1);
    }
  }
  _teardownAll() {
    for (const item of this._items) item.el.remove();
    this._items = [];
  }
}

// ── Workspace ───────────────────────────────────────────────────────────

class Workspace extends Events {
  constructor(app) {
    super();
    this._app = app;
    this.leftRibbon = new WorkspaceRibbon('left');
    this.rightRibbon = new WorkspaceRibbon('right');
    this._layoutReadyCallbacks = [];
    this._layoutReady = false;
    this._editorExtensions = [];
    // action -> handler (Obsidian's name; Smart Connections reads it). Jasper
    // routes no OS link to plugin handlers: deep_link.rs allows its own only.
    this.protocolHandlers = new Map();
    // `suggests` is Obsidian's name (Kanban looks up the Tasks plugin's
    // suggest in it); `_suggests` is the alias editor_suggest.js reads.
    this.editorSuggest = {
      suggests: [],
      get _suggests() { return this.suggests; },
      addSuggest(s) { if (s) this.suggests.push(s); },
      removeSuggest(s) {
        const idx = this.suggests.indexOf(s);
        if (idx === -1) return;
        this.suggests.splice(idx, 1);
        s.close?.(); // an unloaded plugin must not leave its popover up
      },
    };
    this.hoverLinkSources = [];
    // Each split is its own root, as in Obsidian. Excalidraw patches
    // WorkspaceLeaf.getRoot to call getRoot() on the split it returns, so
    // without these every leaf.getRoot() threw (Notebook Navigator's view).
    // `doc` and `win`: Copilot, Outliner and Notebook Navigator attach their
    // listeners to the document of a leaf's container.
    const selfRoot = { doc: document, win: window, getRoot() { return this; }, getContainer() { return this; } };
    this.rootSplit = { ...selfRoot, id: 'root', type: 'split', get containerEl() { return document.getElementById('workspace-root-mount'); } };
    // Smart Connections and Excalidraw open a closed sidebar with toggle().
    const sidedock = {
      ...selfRoot,
      type: 'sidedock',
      expand() { if (this.collapsed) this._setOpen(true); },
      collapse() { if (!this.collapsed) this._setOpen(false); },
      toggle() { this._setOpen(this.collapsed); },
    };
    this.leftSplit = { ...sidedock, id: 'left', _setOpen(open) { setLeftPanel(open); }, get collapsed() { return typeof state !== 'undefined' ? !state.leftPanelOpen : false; } };
    this.rightSplit = { ...sidedock, id: 'right', _setOpen(open) { setRightPanel(open); }, get collapsed() { return typeof state !== 'undefined' ? !state.rightPanelOpen : true; } };
  }

  get layoutReady() {
    return this._layoutReady;
  }
  // Not getLeaf(false): that one leaves a pinned tab alone.
  get activeLeaf() {
    return typeof window._getLeaf === 'function' ? window._getLeaf(false) : null;
  }
  getLeavesOfType(viewType) {
    if (typeof window._getLeavesOfType === 'function') {
      return window._getLeavesOfType(viewType) || [];
    }
    return [];
  }
  getRightLeaf(split) {
    if (typeof window._getRightLeaf === 'function') {
      return window._getRightLeaf(split);
    }
    return null;
  }
  getLeftLeaf(split) {
    if (typeof window._getLeftLeaf === 'function') {
      return window._getLeftLeaf(split);
    }
    return null;
  }
  getLeaf(mode, direction) {
    if (!mode) return this.getUnpinnedLeaf();
    if (typeof window._getLeaf === 'function') {
      return window._getLeaf(mode, direction);
    }
    return null;
  }
  createLeafInParent(parent, index) {
    if (parent === this.rightSplit) return this.getRightLeaf(false);
    if (parent === this.leftSplit) return this.getLeftLeaf(false);
    // A split the plugin built (Excalidraw's embedded notes) gets its own
    // leaf. getLeaf(true) opened a tab in the user's pane instead.
    if (typeof WorkspaceParent === 'function' && parent instanceof WorkspaceParent) {
      const leaf = new WorkspaceLeaf(this._app);
      parent.insertChild(index, leaf);
      return leaf;
    }
    return this.getLeaf(true);
  }
  getMostRecentLeaf(_root) {
    return this.activeLeaf;
  }
  // Replaced by workspace_extra.js, which knows about pinned tabs.
  getUnpinnedLeaf() {
    return this.activeLeaf;
  }
  // Documented Workspace members (previously absent). getLeafById matches
  // against the bridge's WorkspaceLeaf objects (root + sidebar); null when no
  // leaf with that id is live. getLastOpenFiles lists the path of every open
  // tab that has one, across all leaves. Obsidian orders by recency and keeps
  // closed files too; jasper has no recency stamp, so the approximation is
  // the active leaf first and, within a leaf, its active tab first.
  getLeafById(id) {
    if (id == null) return null;
    let found = null;
    if (typeof window._iterateAllLeaves === 'function') {
      window._iterateAllLeaves(leaf => { if (!found && leaf && leaf.id === id) found = leaf; });
    }
    return found;
  }
  getLastOpenFiles() {
    const out = [];
    const wsState = (typeof state !== 'undefined' && state && state.workspace) || null;
    if (wsState && wsState.root && typeof getAllLeafIds === 'function' && typeof findNodeById === 'function') {
      const first = (isFirst) => (a, b) => Number(isFirst(b)) - Number(isFirst(a));
      const leaves = getAllLeafIds(wsState.root)
        .map(id => findNodeById(wsState.root, id))
        .filter(Boolean)
        .sort(first(l => l.id === wsState.activeLeafId));
      for (const leaf of leaves) {
        const tabs = (leaf.tabs || []).slice().sort(first(t => t.id === leaf.activeTabId));
        for (const tab of tabs) {
          if (typeof tab.path === 'string' && tab.path && !out.includes(tab.path)) out.push(tab.path);
        }
      }
      return out;
    }
    // No workspace state (headless fixtures): one file per live leaf.
    if (typeof window._iterateAllLeaves === 'function') {
      window._iterateAllLeaves(leaf => {
        const vs = leaf && typeof leaf.getViewState === 'function' ? leaf.getViewState() : null;
        const file = vs && vs.state ? vs.state.file : null;
        if (file && !out.includes(file)) out.push(file);
      });
    }
    return out;
  }
  setActiveLeaf(leaf, _params) {
    if (typeof window._setActiveLeaf === 'function') {
      window._setActiveLeaf(leaf);
    }
  }
  revealLeaf(leaf) {
    if (typeof window._revealLeaf === 'function') {
      window._revealLeaf(leaf);
    }
  }
  detachLeavesOfType(viewType) {
    if (typeof window._detachLeavesOfType === 'function') {
      window._detachLeavesOfType(viewType);
    }
  }
  async openLinkText(linktext, sourcePath, newLeaf, openViewState) {
    if (typeof window._openLinkText === 'function') {
      return await window._openLinkText(linktext, sourcePath, newLeaf, openViewState);
    }
  }
  iterateRootLeaves(callback) {
    if (typeof window._iterateRootLeaves === 'function') {
      window._iterateRootLeaves(callback);
    }
  }
  // `parent`: one of the splits above or a plugin's own. Homepage passes
  // `floatingSplit`, which is always empty here: no leaves.
  iterateLeaves(parent, callback) {
    if (parent === this.rootSplit) this.iterateRootLeaves(callback);
    else if (parent === this.leftSplit || parent === this.rightSplit) {
      this.iterateAllLeaves(leaf => { if (leaf._side === parent.id) callback(leaf); });
    } else if (typeof WorkspaceParent === 'function' && parent instanceof WorkspaceParent) {
      for (const child of parent.children) {
        if (child instanceof WorkspaceParent) this.iterateLeaves(child, callback);
        else callback(child);
      }
    }
  }
  // See workspace_layout.js. Homepage replaces all open tabs through these.
  getLayout() {
    return window._getPluginLayout();
  }
  async changeLayout(layout) {
    await window._changePluginLayout(layout);
  }
  iterateAllLeaves(callback) {
    if (typeof window._iterateAllLeaves === 'function') {
      window._iterateAllLeaves(callback);
    }
  }
  getActiveFile() {
    if (typeof window._getActiveFile === 'function') {
      return window._getActiveFile(this._app);
    }
    return null;
  }
  // The active file view, or the first open one when a non-file view (a
  // sidebar, a plugin panel) has focus. Smart Connections, Notebook Navigator.
  getActiveFileView() {
    const isFile = v => v instanceof FileView && v.navigation !== false;
    const active = this.getActiveViewOfType(FileView);
    if (isFile(active)) return active;
    let found = null;
    this.iterateRootLeaves(leaf => { if (!found && isFile(leaf.view) && leaf.view.file) found = leaf.view; });
    return found;
  }
  getActiveViewOfType(type) {
    if (typeof window._getActiveViewOfType === 'function') {
      return window._getActiveViewOfType(type);
    }
    return null;
  }
  // The focused Markdown editor (Templater reads `.file` and `.editor` off it).
  // Settable: Obsidian plugins assign it for their own embedded editors (Kanban).
  get activeEditor() {
    if (this._activeEditor) return this._activeEditor;
    const view = this.getActiveViewOfType(MarkdownView);
    return view?.editor?.cm ? view : null;
  }
  set activeEditor(value) { this._activeEditor = value; }
  getActiveMarkdownView() {
    return this.getActiveViewOfType?.('markdown') || null;
  }
  onLayoutReady(callback) {
    if (this._layoutReady) {
      if (typeof callback === 'function') callback();
    } else if (typeof callback === 'function') {
      this._layoutReadyCallbacks.push(callback);
    }
  }
  registerHoverLinkSource(source, info) {
    this.hoverLinkSources.push({ source, displayText: info?.displayText || source, info });
  }
  unregisterHoverLinkSource(source) {
    const idx = this.hoverLinkSources.findIndex(e => e.source === source);
    if (idx !== -1) this.hoverLinkSources.splice(idx, 1);
  }
  _flushLayoutReady() {
    this._layoutReady = true;
    const queue = this._layoutReadyCallbacks.slice();
    this._layoutReadyCallbacks = [];
    for (const cb of queue) {
      try { cb(); } catch (err) {
        console.error('[plugins] onLayoutReady callback threw', err);
      }
    }
  }
  registerEditorExtension(ext) {
    this._editorExtensions.push(ext);
    window._reconfigurePluginEditorExtensions?.(this._editorExtensions.slice());
  }
  unregisterEditorExtension(ext) {
    const idx = this._editorExtensions.indexOf(ext);
    if (idx !== -1) this._editorExtensions.splice(idx, 1);
    window._reconfigurePluginEditorExtensions?.(this._editorExtensions.slice());
  }
  updateOptions() {
    window._reconfigurePluginEditorExtensions?.(this._editorExtensions.slice());
  }
  get containerEl() {
    return document.querySelector('.workspace') || document.body;
  }
}

// Gives an object literal Obsidian's Events methods and keeps its getters.
function _withEvents(target) {
  target._listeners = Object.create(null);
  return Object.setPrototypeOf(target, Events.prototype);
}

// ── Core plugins (app.internalPlugins) ─────────────────────────────────

// Obsidian's core-plugin ids (docs/VAULT.md), plus `markdown-importer`, the
// id behind Obsidian's Format converter.
const _OBSIDIAN_CORE_PLUGIN_IDS = [
  'file-explorer', 'global-search', 'switcher', 'graph', 'backlink', 'canvas',
  'outgoing-link', 'tag-pane', 'footnotes', 'properties', 'page-preview',
  'daily-notes', 'templates', 'note-composer', 'command-palette', 'slash-command',
  'editor-status', 'bookmarks', 'zk-prefixer', 'random-note', 'outline',
  'word-count', 'slides', 'audio-recorder', 'workspaces', 'file-recovery',
  'publish', 'sync', 'bases', 'webviewer', 'markdown-importer', 'starred',
];
// Ids that differ in Jasper (docs/VAULT.md table); null = no Jasper
// equivalent, so the plugin always reports disabled. Unlisted ids match.
const _OBSIDIAN_TO_JASPER_CORE_ID = {
  'file-explorer': 'files',
  'global-search': 'search',
  'switcher': 'quick-switcher',
  'backlink': 'backlinks',
  'outgoing-link': 'outgoing-links',
  'tag-pane': 'tags-view',
  'slash-command': 'slash-commands',
  'zk-prefixer': 'unique-note-creator',
  'webviewer': 'web-viewer',
  'footnotes': 'footnotes-view',
  'properties': 'properties-view',
  'markdown-importer': 'format-converter',
  'editor-status': null,
  // Bookmarks' predecessor, which Obsidian still lists as disabled. Iconize
  // reads `.enabled` off it without a check.
  'starred': null,
};

// The canvas core plugin's view creator and Component state, as Excalidraw's
// canvasNodeFactory drives them: `if (!p._loaded) await p.load()`, then
// `p.views.canvas(leaf).canvas` (obsidian/views.js CanvasView). Loading on
// demand does not change the user's enable-state, as in Obsidian.
function _addCanvasInternals(entry) {
  let loadedOnDemand = false;
  Object.defineProperty(entry, '_loaded', {
    enumerable: false,
    get() { return loadedOnDemand || entry.enabled; },
  });
  entry.load = function load() { loadedOnDemand = true; };
  entry.views = { canvas: leaf => new CanvasView(leaf) };
}

// The `instance` object of one core plugin: only the members plugins in the
// corpus read. Getters, so a value is never stale after a settings change.
function _coreInstance(cid) {
  const inst = { id: cid };
  if (cid === 'daily-notes') {
    Object.defineProperty(inst, 'options', {
      enumerable: true,
      get() {
        const vc = (typeof state !== 'undefined' && state?.vaultConfig) || {};
        return {
          folder: vc.daily_notes_folder || '',
          // Empty when unset, as in Obsidian: consumers apply their own
          // default, and periodic-notes treats any value as a custom one.
          format: vc.daily_notes_format || '',
          template: vc.daily_notes_template || '',
        };
      },
    });
  } else if (cid === 'templates') {
    // Kanban's settings page reads `options.folder` (Obsidian's key).
    Object.defineProperty(inst, 'options', {
      enumerable: true,
      get() {
        const vc = (typeof state !== 'undefined' && state?.vaultConfig) || {};
        return { folder: vc.template_folder_location || '' };
      },
    });
  } else {
    inst.options = {};
  }
  if (cid === 'sync') {
    // Smart Connections calls syncStatus.startsWith(). Obsidian's own Sync
    // never runs here, so: no status, not syncing.
    inst.syncStatus = '';
    inst.syncing = false;
  }
  if (cid === 'bookmarks') {
    // Same shape as Obsidian's: .jasper/bookmarks.json `items`
    // (sidebar_views_content.js keeps state.bookmarkItems in step with it).
    Object.defineProperty(inst, 'items', {
      enumerable: true,
      get() {
        const items = typeof state !== 'undefined' ? state?.bookmarkItems : null;
        return Array.isArray(items) ? items : [];
      },
    });
  }
  if (cid === 'global-search') {
    inst.openGlobalSearch = (query) => { if (typeof _runVaultSearch === 'function') _runVaultSearch(String(query ?? '')); };
  }
  if (cid === 'file-explorer') {
    inst.revealInFolder = (file) => window._fileExplorerLeaf?.(window.__pluginApp)?.view.revealInFolder(file);
  }
  if (cid === 'workspaces') {
    // Homepage lists these and can open one as the home page.
    Object.defineProperty(inst, 'workspaces', {
      enumerable: true,
      get() { return typeof _savedLayouts === 'function' ? { ..._savedLayouts() } : {}; },
    });
    inst.loadWorkspace = (name) => (typeof applyWorkspaceLayout === 'function' ? applyWorkspaceLayout(name) : undefined);
  }
  if (cid === 'bases') {
    // View type id -> registration (TaskNotes removes its own from here).
    Object.defineProperty(inst, 'registrations', {
      enumerable: true,
      get() { return window.__pluginApp?.viewRegistry?._basesViews || {}; },
    });
  }
  return inst;
}

// ── Locale week spec (window._bundledLocaleWeekSpec) ───────────────────

// Obsidian leaves the startup moment locale's week spec here; Calendar reads
// `.dow` for its "Locale default" option and restores it with
// moment.updateLocale. Jasper's locale default is its own first-day-of-week
// setting (dtPrefs, date_fmt.js). `doy` follows moment's locales: Monday
// starts use ISO weeks (4), Sunday 6, Saturday 12. A plugin's assignment wins.
function _installBundledLocaleWeekSpec() {
  if (Object.getOwnPropertyDescriptor(window, '_bundledLocaleWeekSpec')) return;
  let assigned;
  Object.defineProperty(window, '_bundledLocaleWeekSpec', {
    configurable: true,
    get() {
      if (assigned !== undefined) return assigned;
      let dow = null;
      try { if (typeof dtPrefs === 'function') dow = dtPrefs().firstDay; } catch (_) { /* fall through */ }
      if (!Number.isInteger(dow) || dow < 0 || dow > 6) {
        const week = window.moment?.localeData?.()?._week;
        if (week && Number.isInteger(week.dow)) return { dow: week.dow, doy: week.doy };
        dow = 0;
      }
      return { dow, doy: dow === 1 ? 4 : 6 + dow };
    },
    set(v) { assigned = v; },
  });
}

// ── Embedded markdown editor ────────────────────────────────────────────
// Obsidian has no public MarkdownEditor class. Kanban (and others) take it
// from an md embed: the grandparent prototype of `embed.editMode` is the
// class they subclass, then `addChild(new Sub(app, containerEl, owner))`
// and read `.cm` at once. A bare class there made addChild throw inside a
// Preact effect, which stops every later render: Kanban showed no lanes.
// This is a small CM6 editor on Jasper's shared modules (one
// @codemirror/state, so plugin extensions work), not the live-preview one.
function _markdownEditorBase() {
  const Base = typeof Component === 'function' ? Component : class {};
  return class MarkdownEditor extends Base {
    constructor(app, containerEl, owner) {
      super();
      this.app = app || null;
      this.owner = owner || null;
      this.containerEl = containerEl || document.createElement('div');
      this.editorEl = this.containerEl;
      this.cm = null;
      this.editor = null;
      const m = window.JasperEditor?.modules;
      if (!m) return; // no editor bundle (headless fixture without it)
      const { EditorView } = m['@codemirror/view'];
      const { EditorState } = m['@codemirror/state'];
      // buildLocalExtensions waits for the first set(): Tasks and TaskNotes read
      // `this.options` in it, which they assign after super().
      this.cm = new EditorView({ state: EditorState.create({ doc: '' }), parent: this.containerEl });
      this.editor = typeof Editor === 'function' ? new Editor(this.cm, this) : null;
    }
    get activeCM() { return this.cm; }
    buildLocalExtensions() {
      const m = window.JasperEditor.modules;
      const { EditorView, keymap } = m['@codemirror/view'];
      const { history, defaultKeymap, historyKeymap } = m['@codemirror/commands'];
      return [
        history(),
        keymap.of([...defaultKeymap, ...historyKeymap]),
        EditorView.lineWrapping,
        EditorView.updateListener.of(u => this.onUpdate(u, u.docChanged)),
      ];
    }
    onUpdate(_update, _changed) {}
    getFile() { return this.owner?.file || null; }
    get() { return this.cm ? this.cm.state.doc.toString() : ''; }
    // `clear`: a new document, without the undo history of the last one.
    set(data, clear) {
      if (!this.cm) return;
      const { EditorState, Transaction } = window.JasperEditor.modules['@codemirror/state'];
      const fresh = clear || !this._configured;
      if (fresh) {
        this._configured = true;
        this.cm.setState(EditorState.create({ doc: '', extensions: this.buildLocalExtensions() }));
      }
      this.cm.dispatch({
        changes: { from: 0, to: this.cm.state.doc.length, insert: String(data ?? '') },
        annotations: fresh ? Transaction.addToHistory.of(false) : [],
      });
    }
    focus() { this.cm?.focus(); }
    destroy() {
      if (this.cm && !this._destroyed) this.cm.destroy();
      this._destroyed = true;
    }
    onunload() { this.destroy(); }
  };
}

// Obsidian's app.secretStorage (1.11): vault-scoped secrets shared by every
// trusted plugin in the vault, kept in the OS keychain under
// `plugin-secret.<vault id>.<id>` (Rust: keychain/plugin_secrets.rs). The API
// is synchronous, so the values are read into memory before a plugin runs
// (_ensureLoaded, awaited by the plugin loader) and writes go through to the
// keychain in the background. A plugin-free vault never reads them.
const _SECRET_ID_RE = /^[a-z0-9-]{1,64}$/;
const _SECRET_MAX_BYTES = 8 * 1024; // keychain.rs MAX_VALUE_LEN
class SecretStorage extends Events {
  constructor(app) {
    super();
    this._app = app;
    this._values = new Map();
    this._loadedFor = null;
    this._loading = null;
  }

  _checkId(id) {
    if (typeof id !== 'string' || !_SECRET_ID_RE.test(id)) {
      throw new Error(`Invalid secret id "${id}": use lowercase letters, digits and dashes (1-64)`);
    }
  }

  // Validated here so memory and the keychain never disagree: a value Rust
  // would refuse is refused before the in-memory write.
  _write(id, value) {
    if (!window.__TAURI__ || typeof api === 'undefined' || typeof api.pluginSecretSet !== 'function') return;
    api.pluginSecretSet(id, value).catch(err => console.error(`[secretStorage] could not store "${id}":`, err));
  }

  setSecret(id, secret) {
    this._checkId(id);
    const value = secret == null ? '' : String(secret);
    if (value.includes('\0') || new TextEncoder().encode(value).length > _SECRET_MAX_BYTES) {
      throw new Error(`Secret "${id}" must be at most ${_SECRET_MAX_BYTES} bytes with no NUL`);
    }
    // '' is kept as '' (plugins clear a secret this way and read it back);
    // the keychain entry is deleted.
    this._values.set(id, value);
    this._write(id, value);
  }

  getSecret(id) {
    this._checkId(id);
    return this._values.has(id) ? this._values.get(id) : null;
  }

  listSecrets() {
    return [...this._values.keys()].sort();
  }

  deleteSecret(id) {
    this._checkId(id);
    this._values.delete(id);
    this._write(id, '');
  }

  async _ensureLoaded() {
    const key = this._app?._vaultRoot || '';
    if (this._loadedFor === key) return;
    if (this._loading?.key === key) return this._loading.promise;
    // Started a tick later, so the body can compare against `promise`.
    const promise = Promise.resolve().then(async () => {
      let values = {};
      if (window.__TAURI__ && typeof api !== 'undefined' && typeof api.pluginSecretsLoad === 'function') {
        try {
          await api.waitForPendingWrites?.(); // a write still queued must be read back
          values = await api.pluginSecretsLoad();
        } catch (err) {
          console.warn('[secretStorage] could not read plugin secrets:', err);
        }
      }
      if (this._loading?.promise !== promise) return; // reset or vault changed meanwhile
      this._values = new Map(Object.entries(values || {}));
      this._loadedFor = key;
      this._loading = null;
    });
    this._loading = { key, promise };
    return promise;
  }

  // All plugins unloaded (vault switch, reload): drop the values from memory.
  _reset() {
    this._values = new Map();
    this._loadedFor = null;
    this._loading = null;
  }
}

// ── App singleton ───────────────────────────────────────────────────────

class App {
  constructor() {
    this.vault = new Vault(this);
    const ws = this;
    try { _installBundledLocaleWeekSpec(); } catch (_) { /* non-DOM fixture */ }
    this.scope = typeof Scope === 'function' ? new Scope() : null;
    // Obsidian's scope stack (modals push one, pop it on close). Six corpus
    // plugins call it unguarded. Jasper's Scope does not dispatch keys, so
    // this only tracks the stack; registered handlers do not run.
    const rootScope = this.scope;
    const scopeStack = [];
    this.keymap = {
      getRootScope: () => rootScope,
      getActiveScope: () => scopeStack[scopeStack.length - 1] || rootScope,
      pushScope(scope) { if (scope) scopeStack.push(scope); },
      popScope(scope) {
        const i = scopeStack.lastIndexOf(scope);
        if (i !== -1) scopeStack.splice(i, 1);
      },
    };
    this.workspace = new Workspace(this);
    this._wireWorkspaceEvents();
    this.secretStorage = new SecretStorage(this);
    let _jasperApi = null;
    Object.defineProperty(this, 'jasper', {
      configurable: true,
      enumerable: true,
      get: () => (_jasperApi ||= (typeof window.__jasperApiFor === 'function'
        ? window.__jasperApiFor(null, this, null)
        : null)),
    });
    const defaultEmbeds = Object.create(null);
    const MarkdownEditorBase = _markdownEditorBase();
    class _MarkdownEmbedEditor extends MarkdownEditorBase {}
    const noopEmbed = (ctx) => ({
      containerEl: ctx?.containerEl || document.createElement('div'),
      editable: false,
      editMode: null,
      showEditor() { this.editMode ||= new _MarkdownEmbedEditor(ctx?.app || ws, null, null); },
      load() {},
      onload() {},
      unload() { this.editMode?.destroy(); },
      onunload() {},
    });
    for (const ext of ['md', 'canvas', 'png', 'jpg', 'jpeg', 'gif', 'svg', 'webp', 'pdf']) {
      defaultEmbeds[ext] = noopEmbed;
    }
    this.embedRegistry = {
      embedByExtension: defaultEmbeds,
      registerExtension(ext, factory) { this.embedByExtension[ext] = factory; },
      unregisterExtension(ext) { delete this.embedByExtension[ext]; },
    };
    this.hotkeyManager = {
      customKeys: Object.create(null),
      defaultKeys: Object.create(null),
      addDefaultHotkeys() {},
      removeDefaultHotkeys() {},
      getHotkeys(id) { return this.defaultKeys[id] || []; },
      getBakedHotkeys(id) { return this.defaultKeys[id] || []; },
    };
    this.metadataCache = typeof MetadataCache === 'function'
      ? new MetadataCache(this)
      : Object.assign(new Events(), {
          getCache: () => null,
          getFileCache: () => null,
          getFirstLinkpathDest: () => null,
          getBacklinksForFile: () => ({ data: new Map() }),
        });

    this._propertyTypes = Object.create(null);
    this.metadataTypeManager = {
      registerPropertyType(name, type) {
        if (typeof name !== 'string' || !name.trim() || typeof type !== 'string' || !type.trim()) return;
        const trimmed = name.trim();
        ws._propertyTypes[trimmed.toLowerCase()] = { name: trimmed, type: type.trim() };
      },
      unregisterPropertyType(name, type) {
        if (typeof name !== 'string' || !name.trim()) return;
        const key = name.trim().toLowerCase();
        const entry = Object.prototype.hasOwnProperty.call(ws._propertyTypes, key)
          ? ws._propertyTypes[key]
          : null;
        if (entry && (!type || entry.type === type.trim())) {
          delete ws._propertyTypes[key];
        }
      },
      getTypeInfo(name) {
        const key = typeof name === 'string' ? name.trim().toLowerCase() : '';
        const entry = key && Object.prototype.hasOwnProperty.call(ws._propertyTypes, key)
          ? ws._propertyTypes[key]
          : null;
        return entry
          ? { name: entry.name, expected: { type: entry.type } }
          : { name: String(name ?? ''), expected: null };
      },
      get properties() { return ws._propertyTypes; },
      getAllProperties() { return { ...ws._propertyTypes }; },
      setType(name, type) { this.registerPropertyType(name, type); },
      // The type set for a property, else null. `types.json` is read when the
      // app is synced with the vault (_syncFromJasper).
      getAssignedWidget(name) {
        const key = typeof name === 'string' ? name.trim().toLowerCase() : '';
        return this.getTypeInfo(name).expected?.type || (key && ws._assignedTypes?.[key]) || null;
      },
    };

    this.fileManager = {
      generateMarkdownLink(file, sourcePath, subpath, alias) {
        const target = ws.metadataCache?.fileToLinktext
          ? ws.metadataCache.fileToLinktext(file, sourcePath || '', true)
          : (file?.name || file?.path || '').replace(/\.md$/, '');
        const sub = subpath ? String(subpath) : '';
        return alias ? `[[${target}${sub}|${alias}]]` : `[[${target}${sub}]]`;
      },
      async createNewNote(folder, filename = 'Untitled', content = '') {
        const rawDir = typeof folder === 'string' ? folder : (folder?.path || '');
        const dir = rawDir === '/' ? '' : rawDir.replace(/^\/+|\/+$/g, '');
        const base = String(filename || 'Untitled').trim() || 'Untitled';
        const fileWithExt = /\.[a-z0-9]+$/i.test(base) ? base : `${base}.md`;
        const joined = dir ? `${dir}/${fileWithExt}` : fileWithExt;
        const rel = typeof normalizePath === 'function' ? normalizePath(joined) : joined.replace(/\/+/g, '/');
        return await ws.vault.create(rel === '/' ? fileWithExt : rel, content);
      },
      // As Obsidian's: a free name, and the folder is created when missing.
      async createNewFile(folder, name = 'Untitled', extension = 'md', content = '') {
        const dir = _normVaultRel(typeof folder === 'string' ? folder : (folder?.path || ''));
        if (dir && !ws.vault.getFolderByPath(dir)) await ws.vault.createFolder(dir);
        const stem = String(name || '').trim() || 'Untitled';
        return await ws.vault.create(ws.vault.getAvailablePath(dir ? `${dir}/${stem}` : stem, extension), content);
      },
      async createNewMarkdownFile(folder, filename = 'Untitled', content = '') {
        return await this.createNewNote(folder, filename, content);
      },
      // Documented FileManager members. getAvailablePathForAttachment resolves
      // a unique attachment destination per the vault's attachment settings,
      // creating the parent folder when missing; getNewFileParent returns the
      // TFolder new notes should land in per the new-file location setting.
      // Both read vault.getConfig, so a plugin's setConfig override and the
      // user's settings resolve the same way.
      async getAvailablePathForAttachment(filename, sourcePath) {
        // Obsidian's attachmentFolderPath encoding (see Vault.getConfig):
        // '/' root, './' the note's folder, './x' a subfolder of it, 'x' a
        // vault folder.
        const cfg = String(ws.vault.getConfig('attachmentFolderPath') || '/');
        const src = typeof sourcePath === 'string' ? sourcePath : '';
        const srcDir = src ? _normVaultRel(src).split('/').slice(0, -1).join('/') : '';
        let dir = '';
        if (cfg.startsWith('./')) {
          const sub = _normVaultRel(cfg.slice(2));
          dir = [srcDir, sub].filter(Boolean).join('/');
        } else if (cfg !== '/') {
          dir = _normVaultRel(cfg);
        }
        if (dir && !this._dirExists(dir)) {
          try { await ws.vault.createFolder(dir); } catch (_) { /* exists */ }
        }
        const clean = String(filename || 'attachment').replace(/[\\/:]/g, '-').trim() || 'attachment';
        const dot = clean.lastIndexOf('.');
        const stem = dot > 0 ? clean.slice(0, dot) : clean;
        const ext = dot > 0 ? clean.slice(dot) : '';
        let candidate = dir ? `${dir}/${clean}` : clean;
        let n = 1;
        while (this._pathTaken(candidate)) {
          candidate = dir ? `${dir}/${stem} ${n}${ext}` : `${stem} ${n}${ext}`;
          n += 1;
        }
        return candidate;
      },
      // Mirrors the app's own _newNoteFolder (modals_note.js): root, the
      // source note's folder, or the configured folder. A folder that does
      // not exist yet falls back to the root, as there is no TFolder for it.
      getNewFileParent(sourcePath, _newFilePath) {
        const loc = (ws.vault && ws.vault.getConfig('newFileLocation')) || 'root';
        const src = typeof sourcePath === 'string' ? sourcePath : '';
        let dir = '';
        if (loc === 'current' && src) {
          dir = _normVaultRel(src).split('/').slice(0, -1).join('/');
        } else if (loc === 'folder') {
          dir = _normVaultRel(ws.vault.getConfig('newFileFolderPath') || '');
        }
        return (dir && ws.vault.getFolderByPath(dir)) || ws.vault.getRoot();
      },
      _dirExists(dir) {
        const list = (ws.vault?.app?._fileList) || [];
        const d = dir.endsWith('/') ? dir : dir + '/';
        return list.some(p => p === d || p.startsWith(d));
      },
      _pathTaken(path) {
        const list = (ws.vault?.app?._fileList) || [];
        const norm = _normVaultRel(path);
        return list.some(p => p === norm || p === norm + '/');
      },
      async renameFile(file, newPath) {
        if (!file || !file.path) return;
        const oldPath = file.path;
        await ws.vault.rename(file, newPath);
        if (typeof _remapOpenTabsForRename === 'function') {
          _remapOpenTabsForRename(oldPath, file.path);
        }
      },
      async trashFile(file) {
        const mode = (typeof state !== 'undefined' && state?.vaultConfig?.delete_mode) || 'system';
        const useSystem = mode !== 'trash';
        try {
          await ws.vault.trash(file, useSystem);
          return true;
        } catch (_) {
          return false;
        }
      },
      async processFrontMatter(file, fn, options) {
        if (!file || file.extension !== 'md' || typeof fn !== 'function') return;
        await ws.vault.process(file, (content) => {
          const info = getFrontMatterInfo(content);
          let fm = {};
          if (info.exists && info.frontmatter) {
            // Throws on YAML it cannot read, as Obsidian does. The block is
            // written back whole, so going on with {} erased every property.
            const parsed = parseYaml(info.frontmatter);
            if (parsed != null && (typeof parsed !== 'object' || Array.isArray(parsed))) {
              throw new Error(`The properties of "${file.path}" are not a list of names and values`);
            }
            fm = parsed || {};
          }
          fn(fm);
          const keys = Object.keys(fm);
          if (keys.length === 0) {
            return info.exists ? content.slice(info.contentStart) : content;
          }
          let yamlText = typeof stringifyYaml === 'function' ? stringifyYaml(fm) : '';
          if (yamlText && !yamlText.endsWith('\n')) yamlText += '\n';
          if (info.exists) {
            const body = content.slice(info.contentStart);
            return `---\n${yamlText}---\n${body}`;
          }
          return `---\n${yamlText}---\n${content}`;
        }, options);
      },
      async promptForDeletion(file) {
        if (!file?.path) return false;
        if (typeof showConfirmDeleteDialog === 'function' && document.getElementById('confirm-delete-dialog')) {
          const ok = await showConfirmDeleteDialog(file.path);
          if (!ok) return false;
        } else if (typeof window.confirm === 'function') {
          if (!(await window.confirm(`Delete "${file.path}"?`))) return false;
        }
        return await this.trashFile(file);
      },
      promptForFileDeletion(file) { return this.promptForDeletion(file); },
      async promptForFileRename(file) {
        if (!file?.path || typeof startRename !== 'function') return;
        await startRename({ type: file instanceof TFolder ? 'folder' : 'file' }, file.path);
      },
    };

    this.vault.configDir = '.jasper';
    this.commands = {
      _map: Object.create(null),
      get commands() { return this._map; },
      findCommand(id) { return this._map[id] || null; },
      listCommands() { return Object.values(this._map); },
      addCommand(cmd) {
        if (!cmd || !cmd.id) return;
        this._map[cmd.id] = cmd;
        if (typeof window.registerPluginCommand === 'function') {
          window.registerPluginCommand(cmd);
        }
      },
      removeCommand(id) {
        delete this._map[id];
        if (typeof window.unregisterPluginCommand === 'function') {
          window.unregisterPluginCommand(id);
        }
      },
      isCommandAvailable(id) {
        const cmd = this._map[id];
        if (!cmd) return false;
        if (typeof cmd.editorCheckCallback === 'function') {
          const mdView = ws.workspace.getActiveViewOfType(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
          const ed = mdView?.editor?.cm ? mdView.editor : null;
          if (!ed) return false;
          try { return !!cmd.editorCheckCallback(true, ed, mdView); } catch (_) { return false; }
        }
        if (typeof cmd.editorCallback === 'function') {
          const mdView = ws.workspace.getActiveViewOfType(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
          return !!mdView?.editor?.cm;
        }
        if (typeof cmd.checkCallback === 'function') {
          try { return !!cmd.checkCallback(true); } catch (_) { return false; }
        }
        return typeof cmd.callback === 'function';
      },
      executeCommandById(id) {
        const cmd = this._map[id];
        if (!cmd) return false;
        try {
          if (typeof cmd.editorCheckCallback === 'function') {
            const mdView = ws.workspace.getActiveViewOfType(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
            const ed = mdView?.editor?.cm ? mdView.editor : null;
            if (!ed || !cmd.editorCheckCallback(true, ed, mdView)) return false;
            cmd.editorCheckCallback(false, ed, mdView);
            return true;
          }
          if (typeof cmd.editorCallback === 'function') {
            const mdView = ws.workspace.getActiveViewOfType(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
            const ed = mdView?.editor?.cm ? mdView.editor : null;
            if (!ed) return false;
            cmd.editorCallback(ed, mdView);
            return true;
          }
          if (typeof cmd.checkCallback === 'function') {
            if (!cmd.checkCallback(true)) return false;
            cmd.checkCallback(false);
            return true;
          }
          if (typeof cmd.callback === 'function') {
            cmd.callback();
            return true;
          }
        } catch (e) {
          console.error('[plugins] command callback threw', e);
        }
        return false;
      },
      _teardownAll() {
        for (const id of Object.keys(this._map)) {
          if (typeof window.unregisterPluginCommand === 'function') {
            window.unregisterPluginCommand(id);
          }
        }
        this._map = Object.create(null);
      },
    };
    this.statusBar = {
      registerStatusBarItem(el) {
        const container = document.querySelector('.status-bar');
        if (container) container.appendChild(el);
      },
    };
    this.setting = {
      _tabs: [],
      addSettingTab(tab) { this._tabs.push(tab); },
      removeSettingTab(tab) {
        const idx = this._tabs.indexOf(tab);
        if (idx !== -1) this._tabs.splice(idx, 1);
      },
      open(tab) {
        if (typeof window.openSettings === 'function') {
          const own = this._tabs.some(t => t.id === tab?.id);
          window.openSettings(own ? `plugin:${tab.id}` : (tab?.id || 'general'));
        }
      },
      // Returns the tab, as Obsidian does: TaskNotes calls update() on it.
      openTabById(id) {
        this.open({ id });
        return this.findTabById(id);
      },
      findTabById(id) { return this._tabs.find(t => t.id === id) || null; },
      get activeTab() {
        return typeof _shownPluginTab !== 'undefined' ? _shownPluginTab : null;
      },
      // Sub-pages of a plugin's settings, by name or as a SettingPage object
      // (settings_declarative.js). null when the tab or a page is not there.
      openPagePath(tabId, names) {
        const tab = this.findTabById(tabId);
        if (!tab?._hasPages?.(names)) return null;
        this.openTabById(tabId);
        tab._openPages([...names]);
        return tab;
      },
      navigateToPage(tab, names) { return tab ? this.openPagePath(tab.id, names) : null; },
      openPage(page) { return !!this.activeTab?._openPageObject?.(page); },
      closePage() { this.activeTab?._closePage?.(); },
      scrollToDefinition(tab, definition) {
        tab?.getElementForDefinition?.(definition)?.scrollIntoView({ block: 'center' });
      },
      // Obsidian's names: Smart Connections reads pluginTabs; Copilot,
      // Excalidraw and Importer call close().
      get pluginTabs() { return this._tabs; },
      close() { if (typeof window.closeSettings === 'function') window.closeSettings(); },
    };
    this.viewRegistry = {
      _views: {},
      get viewByType() { return this._views; }, // Obsidian's name
      // View type of a .base view -> registration, drawn by bases_host.js.
      _basesViews: Object.create(null),
      registerBasesView(id, registration) {
        if (!id || typeof registration?.factory !== 'function' || this._basesViews[id]) return false;
        this._basesViews[id] = registration;
        window._basesViewsChanged?.(id); // an open base may be waiting for it
        return true;
      },
      unregisterBasesView(id) {
        delete this._basesViews[id];
        window._basesViewsChanged?.(id);
      },
      registerView(type, viewCreator) {
        this._views[type] = viewCreator;
        if (typeof window._registerPluginView === 'function') {
          window._registerPluginView(type, viewCreator);
        }
      },
      unregisterView(type) {
        delete this._views[type];
        if (typeof window._unregisterPluginView === 'function') {
          window._unregisterPluginView(type);
        }
      },
      getViewCreator(type) {
        return this._views[type];
      },
      // Extension -> view type, seeded with what Jasper opens (Obsidian's
      // type names). Homepage reads Object.keys(typeByExtension) to tell
      // openable files apart. A plugin's entry is recorded here only: Jasper
      // routes file opens by its own view table, not this map.
      typeByExtension: (() => {
        const map = { md: 'markdown', canvas: 'canvas', base: 'bases', pdf: 'pdf' };
        for (const e of ['png', 'jpg', 'jpeg', 'gif', 'webp', 'svg', 'bmp', 'ico', 'avif']) map[e] = 'image';
        for (const e of ['mp3', 'wav', 'm4a', 'ogg', 'flac']) map[e] = 'audio';
        for (const e of ['mp4', 'webm', 'mov', 'ogv']) map[e] = 'video';
        return map;
      })(),
      registerExtensions(extensions, type) {
        for (const ext of Array.isArray(extensions) ? extensions : []) {
          if (typeof ext === 'string' && ext) this.typeByExtension[ext] = type;
        }
      },
      unregisterExtensions(extensions) {
        for (const ext of Array.isArray(extensions) ? extensions : []) delete this.typeByExtension[ext];
      },
      getTypeByExtension(ext) { return this.typeByExtension[ext]; },
      isExtensionRegistered(ext) { return Object.prototype.hasOwnProperty.call(this.typeByExtension, ext); },
      _teardownAll() {
        for (const type of Object.keys(this._views)) {
          if (typeof window._unregisterPluginView === 'function') {
            window._unregisterPluginView(type);
          }
        }
        this._views = {};
        for (const id of Object.keys(this._basesViews)) this.unregisterBasesView(id);
      },
    };
    this.markdownPostProcessors = [];
    this.plugins = {
      // id -> manifest of every installed community plugin, enabled or not
      // (Obsidian's shape). Filled by _syncPluginManifests from list_plugins.
      _manifests: Object.create(null),
      get manifests() { return this._manifests; },
      get plugins() {
        return typeof window._getLoadedPluginsMap === 'function' ? window._getLoadedPluginsMap() : {};
      },
      get enabledPlugins() {
        return new Set(typeof window._loadedPluginIds === 'function' ? window._loadedPluginIds() : []);
      },
      getPlugin(id) {
        return typeof window._getLoadedPlugin === 'function' ? window._getLoadedPlugin(id) : null;
      },
      isEnabled(id) {
        return typeof window._getLoadedPlugin === 'function' && !!window._getLoadedPlugin(id);
      },
      getPluginFolder() { return `${ws.vault.configDir}/plugins`; },
      async loadManifests() {
        if (typeof api === 'undefined' || typeof api.listPlugins !== 'function') return;
        try { ws._syncPluginManifests(await api.listPlugins()); } catch (_) { /* keep the last list */ }
      },
      // Enable-state is saved by Jasper's own settings UI, never by plugins.
      requestSaveConfig() {},
      // Session-only, like Obsidian's (the *AndSave variants are not offered).
      // Goes through the normal loader path, which reads main.js only via the
      // hash-pinned read_trusted_plugin_main: an untrusted or changed plugin
      // stays unloaded, so this is no way around the per-device trust gate.
      async enablePlugin(id) {
        if (this.isEnabled(id)) return true;
        const dir = this._absDirs?.[id];
        if (!this._manifests[id] || !dir || typeof window._loadPlugins !== 'function') return false;
        await window._loadPlugins([{ id, dir }], ws);
        return this.isEnabled(id);
      },
      async disablePlugin(id) {
        if (typeof _unloadOnePlugin === 'function') await _unloadOnePlugin(id);
      },
    };
    // Keyed by Obsidian's core-plugin ids, since that is what plugins ask for;
    // `enabled` reads Jasper's live enable-state under the mapped id.
    const internalPluginsMap = Object.create(null);
    for (const cid of _OBSIDIAN_CORE_PLUGIN_IDS) {
      const jasperId = Object.prototype.hasOwnProperty.call(_OBSIDIAN_TO_JASPER_CORE_ID, cid)
        ? _OBSIDIAN_TO_JASPER_CORE_ID[cid]
        : cid;
      internalPluginsMap[cid] = {
        get enabled() {
          if (!jasperId) return false;
          // No enable-state yet (headless fixtures): report enabled, as before.
          const states = typeof state !== 'undefined' ? state?.corePluginStates : null;
          return states ? !!states[jasperId] : true;
        },
        instance: _coreInstance(cid),
      };
      if (cid === 'canvas') _addCanvasInternals(internalPluginsMap[cid]);
    }
    this.internalPlugins = {
      plugins: internalPluginsMap,
      get config() {
        return Object.fromEntries(Object.entries(internalPluginsMap).map(([id, p]) => [id, p.enabled]));
      },
      getPluginById(id) { return internalPluginsMap[id] || null; },
      // Obsidian: the instance when the core plugin is enabled, else null
      // (Templater reads `.options`, Recent Files `.items` off the result).
      getEnabledPluginById(id) {
        const p = internalPluginsMap[id];
        return p && p.enabled ? p.instance : null;
      },
    };
    this.vaultName = '';
    this._fileList = [];
    this._resourceToken = '';
    this._vaultRoot = '';
    // TaskNotes' calendar listens to 'change' and 'changed'. Fired by the core
    // plugin settings and by plugin_loader.js.
    _withEvents(this.internalPlugins);
    _withEvents(this.plugins);
    window._listenForHoverLinks?.(this);
  }

  loadLocalStorage(key) {
    try {
      const vid = (typeof state !== 'undefined' && state?.activeVaultId) || 'default';
      const raw = window.localStorage?.getItem(`jasper-plugin-ls:${vid}:${key}`);
      if (raw == null) return null;
      try { return JSON.parse(raw); } catch (_) { return raw; }
    } catch (_) {
      return null;
    }
  }
  saveLocalStorage(key, value) {
    try {
      const vid = (typeof state !== 'undefined' && state?.activeVaultId) || 'default';
      const lsKey = `jasper-plugin-ls:${vid}:${key}`;
      if (value === null || value === undefined) window.localStorage?.removeItem(lsKey);
      else window.localStorage?.setItem(lsKey, JSON.stringify(value));
    } catch (_) {}
  }

  // Obsidian fires workspace 'resize' when the window or a pane is resized.
  // The window half is here; sidebar and split drags fire it from resize.js
  // and panels_ui.js. 'css-change' comes from themes.js and 'quit' from the
  // window-close flush (listeners.js) through _triggerQuit below. Guarded so
  // a headless fixture without the surrounding app still constructs an App.
  _wireWorkspaceEvents() {
    const app = this;
    try {
      window.addEventListener('resize', () => app.workspace?.trigger('resize'));
    } catch (_) { /* non-DOM fixture */ }
  }
  // Fire workspace 'quit' with the documented Tasks argument, then wait for
  // the work handlers queued. Bounded: Obsidian calls this best effort, and a
  // plugin must not be able to hold the window open.
  async _triggerQuit(timeoutMs = 2000) {
    const tasks = new Tasks();
    this.workspace?.trigger('quit', tasks);
    if (tasks.isEmpty()) return;
    let timer = null;
    await Promise.race([
      tasks.promise(),
      new Promise(resolve => { timer = setTimeout(resolve, timeoutMs); }),
    ]);
    clearTimeout(timer);
  }
  // '#rrggbb'. Excalidraw styles its canvas from it.
  getAccentColor() {
    const css = typeof getComputedStyle === 'function'
      ? getComputedStyle(document.body).getPropertyValue('--accent') : '';
    const rgb = typeof _cssColorToRgb === 'function' ? _cssColorToRgb(css) : null;
    if (!rgb) return this.vault?.getConfig?.('accentColor') || '';
    return '#' + rgb.slice(0, 3).map(c => Math.round(c).toString(16).padStart(2, '0')).join('');
  }
  // Undocumented; Minimal Theme Settings calls both. 'obsidian' is dark,
  // 'moonstone' light, 'system' follows the computer.
  setTheme(name) { this.vault.setConfig('theme', name); }
  // Obsidian applies `baseFontSize` here; setConfig already did.
  updateFontSize() {}
  isDarkMode() {
    const root = typeof document !== 'undefined' ? document.documentElement : null;
    if (root && root.classList.contains('theme-dark')) return true;
    if (root && root.classList.contains('theme-light')) return false;
    return typeof window !== 'undefined' && !!window.matchMedia
      ? window.matchMedia('(prefers-color-scheme: dark)').matches
      : true;
  }

  // Obsidian's appId is the vault's id in obsidian.json: random per vault and
  // per device. Jasper's registry vault id is generated the same way
  // (config/registry.rs new_vault_id), so it is stable for a vault and differs
  // across vaults. Plugins key IndexedDB/localforage caches by it (Notebook
  // Navigator, Dataview, Omnisearch, Excalidraw).
  get appId() {
    const vid = typeof state !== 'undefined' ? state?.activeVaultId : null;
    return typeof vid === 'string' ? vid : '';
  }

  // `list` is list_plugins' result: Obsidian-shaped manifests plus `dir`.
  _syncPluginManifests(list) {
    // Plugins see Obsidian's vault-relative dir (as the loader hands them
    // since loader-node 2b0d332); the absolute folder stays private, for
    // enablePlugin -> _loadPlugins, which still takes it.
    const out = Object.create(null);
    const absDirs = Object.create(null);
    for (const m of Array.isArray(list) ? list : []) {
      if (!m || typeof m.id !== 'string' || !m.id) continue;
      absDirs[m.id] = m.dir;
      out[m.id] = { ...m, dir: `${this.vault.configDir}/plugins/${m.id}` };
    }
    this.plugins._manifests = out;
    this.plugins._absDirs = absDirs;
  }

  _syncFromJasper(vaultName, fileList, resourceToken, vaultRoot) {
    this.vaultName = vaultName || '';
    this._fileList = fileList || [];
    this._resourceToken = resourceToken || '';
    this._vaultRoot = vaultRoot || '';
  }

  // The property types the user set (.jasper/types.json), by lowercase name.
  _loadAssignedTypes() {
    if (!window.__TAURI__ || typeof api === 'undefined' || typeof api.getTypesConfig !== 'function') return;
    api.getTypesConfig().then(types => {
      this._assignedTypes = Object.assign(Object.create(null),
        Object.fromEntries(Object.entries(types || {}).map(([name, type]) => [name.toLowerCase(), type])));
    }).catch(() => { /* no vault: none set */ });
  }

  // Obsidian calls this once per launch, with the layout ready. Empty here: the
  // open tabs are already restored. Homepage puts its own function in its place.
  async runOpeningBehavior(_path) {}
  _teardownPluginRegistrations() {
    window._dropTreeAdditions?.();
    this.commands._teardownAll();
    this.workspace.leftRibbon._teardownAll();
    this.workspace.rightRibbon._teardownAll();
    this.viewRegistry._teardownAll();
    this._propertyTypes = Object.create(null);
    this.markdownPostProcessors.length = 0;
    this.secretStorage._reset();
  }
}
