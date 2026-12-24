/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/views.js
   Obsidian View / ItemView / FileView / TextFileView / MarkdownView /
   WorkspaceLeaf hierarchy for Tier 1 + Tier 2 compatibility.
   ═══════════════════════════════════════════════════════ */

'use strict';

class View extends Component {
  constructor(leaf) {
    super();
    this.leaf = leaf || null;
    this.app = leaf?.app || window.__pluginApp || null;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'view-content-wrapper';
    this.icon = 'document';
    this.navigation = false;
    this.scope = typeof Scope === 'function' ? new Scope() : null;
  }
  getViewType() { return 'empty'; }
  getDisplayText() { return 'View'; }
  getIcon() { return this.icon || 'document'; }
  async onOpen() {}
  async onClose() {}
  async setState(_state, _result) {}
  getState() { return {}; }
  getEphemeralState() { return {}; }
  setEphemeralState(_state) {}
  onResize() {}
  onPaneMenu(_menu, _source) {}
}

class ItemView extends View {
  constructor(leaf) {
    super(leaf);
    // Obsidian's ItemView builds [headerEl, contentEl] inside containerEl,
    // so `this.containerEl.children[1]` === `this.contentEl`.
    this.headerEl = document.createElement('div');
    this.headerEl.className = 'view-header';
    this.titleContainerEl = document.createElement('div');
    this.titleContainerEl.className = 'view-header-title-container';
    this.titleEl = document.createElement('div');
    this.titleEl.className = 'view-header-title';
    this.titleContainerEl.appendChild(this.titleEl);
    this.headerEl.appendChild(this.titleContainerEl);
    this.actionsEl = document.createElement('div');
    this.actionsEl.className = 'view-actions';
    this.headerEl.appendChild(this.actionsEl);

    this.contentEl = document.createElement('div');
    this.contentEl.className = 'view-content';

    this.containerEl.appendChild(this.headerEl);
    this.containerEl.appendChild(this.contentEl);
  }
  addAction(icon, title, callback) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'clickable-icon view-action';
    btn.title = title || '';
    btn.setAttribute('aria-label', title || '');
    if (typeof setIcon === 'function') setIcon(btn, icon);
    if (typeof callback === 'function') this.registerDomEvent(btn, 'click', callback);
    this.actionsEl.appendChild(btn);
    return btn;
  }
}

class FileView extends ItemView {
  constructor(leaf) {
    super(leaf);
    this.file = null;
    this.navigation = true;
    this.allowNoFile = false;
  }
  canAcceptExtension(_extension) { return false; }
  async onLoadFile(file) { this.file = file || null; }
  async onUnloadFile(_file) {}
  async onRename(file) { this.file = file || this.file; }
  // onUnloadFile is due once for every file loaded, before the next file and
  // before onClose. Subclasses replace onLoadFile/onUnloadFile, often without
  // super, so the pairing is kept here.
  async _loadFile(file) {
    if (this._openedFile && this._openedFile !== file) {
      const wasLoaded = this._loaded;
      if (this._saveTimer) await this.save(); // a failed save keeps the old file and its text
      await this._unloadFile();
      if (wasLoaded && !this._loaded) return; // closed meanwhile
    }
    this.file = file || null;
    this._openedFile = this.file;
    await this.onLoadFile(file);
  }
  // Null when there is nothing to wait for.
  _unloadFile() {
    const file = this._openedFile;
    this._openedFile = null;
    return file && this.onUnloadFile !== FileView.prototype.onUnloadFile ? this.onUnloadFile(file) : null;
  }
  getDisplayText() { return this.file ? this.file.basename : 'No file'; }
  getState() { return { file: this.file?.path || null }; }
  async setState(state, result) {
    if (state && typeof state.file === 'string' && this.app?.vault) {
      const f = this.app.vault.getAbstractFileByPath(state.file);
      if (f instanceof TFile) await this._loadFile(f);
    }
    return super.setState(state, result);
  }
}

class EditableFileView extends FileView {}

class TextFileView extends EditableFileView {
  constructor(leaf) {
    super(leaf);
    this.data = '';
    this._saveTimer = null;
  }
  getViewData() { return this.data; }
  setViewData(data, _clear) { this.data = String(data ?? ''); }
  clear() { this.data = ''; }
  // The pane tab showing this view's file; null in a sidebar or detached leaf.
  // Unsaved text is tracked on it (dirty, content, _diskText), so closing,
  // quitting, renaming and outside edits treat a board like a note. Kept once
  // found: the last save of a view may run after its tab left the tree.
  _hostTab() {
    if (typeof findNodeById !== 'function' || typeof state === 'undefined' || !state?.workspace) return null;
    const jLeaf = this._hostTabId ? findNodeById(state.workspace.root, this.leaf?._jasperLeafId) : null;
    this._lastTab = jLeaf?.tabs.find(t => t.id === this._hostTabId) || this._lastTab;
    return this._lastTab && this._lastTab.path === this.file?.path ? this._lastTab : null;
  }
  _markUnsaved(tab) {
    tab._version = (tab._version || 0) + 1;
    if (tab.dirty) return;
    tab._diskText = tab.content;
    tab.dirty = true;
    if (typeof renderTabs === 'function') renderTabs(this.leaf?._jasperLeafId);
  }
  async save() {
    clearTimeout(this._saveTimer);
    this._saveTimer = null;
    delete this._saveBy;
    if (!this.file || !this.app?.vault || this._textDropped) return;
    const text = this.getViewData();
    const tab = this._hostTab();
    if (tab) {
      if (text !== tab.content) this._markUnsaved(tab); // a retry is not another edit
      else if (!tab.dirty) return;
      tab.content = text;
      if (tab._conflict || tab._renaming) return; // saved when that is over, as in saveActiveTab
    }
    const version = tab?._version;
    try {
      await this.app.vault._modify(this.file, text, tab);
    } catch (err) {
      if (tab && err?.code === 'Changed') { await noteExternalChange(tab.path, [tab]); return; }
      if (typeof showToast === 'function') showToast(I18n.t('toast.save_failed', { reason: err?.message || err?.code }));
      throw err;
    }
    if (!tab || tab._version !== version) return; // edited meanwhile: the next save has it
    tab.dirty = false;
    if (typeof renderTabs === 'function') renderTabs(this.leaf?._jasperLeafId);
  }
  requestSave() {
    const tab = this._hostTab();
    if (tab) this._markUnsaved(tab);
    clearTimeout(this._saveTimer);
    this._saveTimer = setTimeout(() => {
      this._saveTimer = null;
      delete this._saveBy;
      this.save().catch(() => {}); // save() has told the user
    }, typeof _saveDelay === 'function' ? _saveDelay(this) : 500);
  }
  async onLoadFile(file) {
    this.file = file || null;
    if (file && this.app?.vault) {
      const wasLoaded = this._loaded;
      const text = await this.app.vault.read(file);
      // Closed (or handed another file) while the read was pending: Jasper
      // can mount a view, unload it and mount a fresh one during one open,
      // and Kanban registers whichever view gets data first.
      if ((wasLoaded && !this._loaded) || this.file !== file) return;
      // Set here, as Obsidian does: subclasses (Kanban) override
      // setViewData without calling super and read this.data later.
      const tab = this._hostTab();
      // Text an earlier view of this tab could not save: show that instead.
      const unsaved = tab?.dirty && typeof tab.content === 'string' ? tab.content : null;
      if (tab && unsaved == null) tab.content = text;
      this.data = unsaved ?? text;
      this.setViewData(this.data, true);
    }
  }
}

class MarkdownView extends TextFileView {
  constructor(leaf, jasperLeafId) {
    super(leaf);
    this._jasperLeafId = jasperLeafId || leaf?._jasperLeafId || null;
    this._cachedEditor = null;
    this._cachedHandle = null;
    this.previewMode = {
      rerender: (_full) => {
        const lid = this._jasperLeafId;
        const jLeaf = lid && typeof findNodeById === 'function' && state?.workspace
          ? findNodeById(state.workspace.root, lid)
          : null;
        const tab = jLeaf?.tabs?.find(t => t.id === jLeaf.activeTabId);
        if (tab && tab.readingView && typeof _showReadingView === 'function') {
          tab._renderedHtml = null;
          _showReadingView(tab, lid);
        }
      },
      type: 'preview',
      getScroll: () => 0,
      applyScroll: () => {},
      getFoldInfo: () => null,
      applyFoldInfo: () => {},
      show: () => {},
      hide: () => {},
    };
    const view = this;
    Object.defineProperty(this.previewMode, 'containerEl', {
      get: () => view._leafDom('editor-content')?.querySelector('.reading-view-body') || view.contentEl,
    });
    // The folds of the live editor: 0-based lines, as in Obsidian.
    this.sourceMode = {
      type: 'source',
      getScroll: () => 0,
      applyScroll: () => {},
      getFoldInfo: () => (typeof _foldInfoOf === 'function' ? _foldInfoOf(view.editor?.cm) : null),
      applyFoldInfo: (info) => { if (typeof _applyFoldInfo === 'function') _applyFoldInfo(view.editor?.cm, info); },
      show: () => {},
      hide: () => {},
    };
    this.modes = { source: this.sourceMode, preview: this.previewMode };
    // Importer reads the rows of a template preview. Jasper's properties
    // panel is not part of the view, so this stays empty.
    this.metadataEditor = { containerEl: document.createElement('div') };
  }
  get currentMode() { return this._currentMode || this.modes[this.getMode()]; }
  set currentMode(mode) { this._currentMode = mode; }
  _leafDom(role) {
    return this._jasperLeafId && typeof _leafEl === 'function' ? _leafEl(this._jasperLeafId, role) : null;
  }
  get inlineTitleEl() {
    return this._leafDom('inline-title') || (this._ownInlineTitleEl ||= document.createElement('div'));
  }
  getViewType() { return 'markdown'; }
  getState() {
    const tab = this._jasperTab();
    return {
      file: this.file?.path || null,
      mode: this.getMode(),
      source: !!tab && typeof _tabIsSourceMode === 'function' && _tabIsSourceMode(tab),
    };
  }
  canAcceptExtension(ext) { return ext === 'md'; }
  // Where to look in the note that is already open: `line` counts from 0,
  // `match.matches` are [start, end] offsets in the text.
  setEphemeralState(eState) {
    const tab = this._jasperTab();
    if (!eState || tab?.type !== 'md') return;
    const id = this._jasperLeafId;
    const { cm } = this.editor || {};
    const range = eState.match?.matches?.[0];
    const keepFocus = !eState.focus;
    if (eState.subpath) {
      this.leaf._goToSubpath(tab.path, String(eState.subpath).replace(/^#/, ''), keepFocus);
    } else if (range && cm) {
      const at = n => Math.max(0, Math.min(Number(n) || 0, cm.state.doc.length));
      cm.dispatch({ selection: { anchor: at(range[0]), head: at(range[1]) }, scrollIntoView: true });
    } else if (Number.isInteger(eState.line)) {
      _scrollEditorToLine(eState.line + 1, id, keepFocus);
    }
    if (eState.rename) _focusInlineTitleForRename(id);
    else if (eState.focus) cm?.focus();
  }
  _jasperTab() {
    if (!this._jasperLeafId || typeof findNodeById !== 'function' || !state?.workspace) return null;
    const jLeaf = findNodeById(state.workspace.root, this._jasperLeafId);
    return jLeaf ? jLeaf.tabs.find(t => t.id === jLeaf.activeTabId) : null;
  }
  get file() {
    const tab = this._jasperTab();
    if (tab?.path && this.app?.vault) {
      return _heldFile(this.app.vault, tab.path);
    }
    return this._file || null;
  }
  set file(val) {
    this._file = val || null;
  }
  getMode() {
    const tab = this._jasperTab();
    return tab?.readingView ? 'preview' : 'source';
  }
  getViewData() {
    const handle = this._jasperLeafId && typeof getEditorHandle === 'function'
      ? getEditorHandle(this._jasperLeafId)
      : null;
    if (handle && typeof handle.getDoc === 'function') return handle.getDoc();
    if (this._ownEditor) return this._ownEditor.get();
    const tab = this._jasperTab();
    if (tab && typeof tab.content === 'string') return tab.content;
    return this.data || '';
  }
  setViewData(data, _clear) {
    const text = String(data ?? '');
    this.data = text;
    this._ownEditor?.set(text);
    const tab = this._jasperTab();
    const handle = this._jasperLeafId && typeof getEditorHandle === 'function'
      ? getEditorHandle(this._jasperLeafId)
      : null;
    const live = handle && typeof handle.setDoc === 'function';
    // Before tab.content moves on: the edit remembers it as what the file holds.
    if (live) handle.setDoc(text);
    else if (tab && !tab.dirty && tab.content !== text) this._markUnsaved(tab);
    if (tab) {
      tab.content = text;
      tab._renderedHtml = null;
    }
    if (live) {
      // shown by setDoc
    } else if (tab?.readingView && this._jasperLeafId && typeof _showReadingView === 'function') {
      _showReadingView(tab, this._jasperLeafId);
    }
  }
  get editor() {
    if (!this._jasperLeafId || typeof getEditorHandle !== 'function') return this._standaloneEditor || null;
    const handle = getEditorHandle(this._jasperLeafId);
    if (!handle) {
      // Reading view, or a note whose editor is not mounted yet. Obsidian's
      // `editor` is never null (Dataview reads `view.editor.cm` on every
      // leaf); `cm` is null here, which is what Jasper's own "is this
      // editable" checks look at.
      if (this._jasperTab()?.type !== 'md' || typeof Editor !== 'function') return null;
      return this._readingEditor || (this._readingEditor = new Editor(null, this));
    }
    if (this._cachedHandle !== handle && typeof Editor === 'function') {
      this._cachedHandle = handle;
      this._cachedEditor = new Editor(handle, this);
    }
    return this._cachedEditor;
  }
  set editor(v) {
    this._standaloneEditor = v;
  }
  // Obsidian's MarkdownView.containerEl is the leaf's `.workspace-leaf-content`
  // (view header + content); plugins query down from it for
  // `.markdown-source-view`, `.cm-editor` and `.view-header`.
  get containerEl() {
    if (this._jasperLeafId && typeof _leafEl === 'function') {
      const dom = _leafEl(this._jasperLeafId, 'editor-content');
      if (dom) return dom.closest('.workspace-leaf-content') || dom;
    }
    return this._fallbackContainerEl || (this._fallbackContainerEl = document.createElement('div'));
  }
  set containerEl(el) {
    this._fallbackContainerEl = el;
  }
  get contentEl() {
    if (this._jasperLeafId && typeof _leafEl === 'function') {
      const tab = this._jasperTab();
      const dom = tab?.readingView
        ? _leafEl(this._jasperLeafId, 'editor-content')?.querySelector('.reading-view-body')
        : _leafEl(this._jasperLeafId, 'editor-body');
      if (dom) return dom;
    }
    return this._fallbackContentEl || (this._fallbackContentEl = document.createElement('div'));
  }
  set contentEl(el) {
    this._fallbackContentEl = el;
  }
  // A view outside the panes has no Jasper editor. It gets a plain one, so the
  // text can be edited and read back.
  _mountOwnEditor() {
    if (this._jasperLeafId || this._ownEditor || typeof _markdownEditorBase !== 'function') return;
    this.containerEl.appendChild(this.contentEl);
    this._ownEditor = new (_markdownEditorBase())(this.app, this.contentEl, this);
    this._ownEditor.set(this.data || '');
    this.editor = this._ownEditor.editor;
    this.register?.(() => this._ownEditor?.destroy());
  }
  getDisplayText() {
    const f = this.file;
    if (f) return f.basename;
    return this._jasperTab()?.title || 'Untitled';
  }
  async save() {
    const tab = this._jasperTab();
    if (tab && this._jasperLeafId && typeof saveActiveTab === 'function') {
      await saveActiveTab(tab.id, this._jasperLeafId); // does nothing without an edit
      return;
    }
    return super.save();
  }
}

// An Events object, as in Obsidian ('pinned-change').
class WorkspaceLeaf extends Events {
  constructor(app, jasperLeafId, opts = {}) {
    super();
    this.app = app || window.__pluginApp || null;
    this.id = jasperLeafId || ('leaf-' + Math.random().toString(36).slice(2, 9));
    this._jasperLeafId = jasperLeafId || null;
    this._side = opts.side || null; // 'left' | 'right' | null (root)
    this._view = null;
    this._viewState = { type: 'empty', state: {} };
    this.parent = null;
    this._pinned = false;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'workspace-leaf';
    this.tabHeaderEl = document.createElement('div');
    this.tabHeaderEl.className = 'workspace-tab-header';
    // Homepage puts this back after it changes a leaf's mode. Jasper keeps no
    // per-pane history, so it is always empty.
    this.history = { backHistory: [], forwardHistory: [], back() {}, forward() {} };
  }
  // The tab this leaf stands for: its pane's active one.
  _jasperTab() {
    if (!this._jasperLeafId || typeof findNodeById !== 'function' || !state?.workspace) return null;
    const jLeaf = findNodeById(state.workspace.root, this._jasperLeafId);
    return jLeaf?.tabs?.find(t => t.id === jLeaf.activeTabId) || null;
  }
  // Jasper pins tabs, so a leaf is pinned while its active tab is.
  get pinned() {
    const tab = this._jasperTab();
    return tab ? !!tab.pinned : this._pinned;
  }
  set pinned(value) {
    this._pinned = !!value;
    const tab = this._jasperTab();
    if (tab) tab.pinned = !!value;
  }
  setPinned(pinned) {
    if (this.pinned === !!pinned) return;
    this.pinned = pinned;
    this.trigger('pinned-change', !!pinned);
    if (this._jasperTab() && typeof requestSaveWorkspace === 'function') requestSaveWorkspace();
  }
  togglePinned() { this.setPinned(!this.pinned); }
  // The live header of the active tab. renderTabs rebuilds it, and carries an
  // icon a plugin put in over to the new one (workspace/views.js).
  _tabHeaderPart(cls) {
    const bar = this._jasperLeafId && typeof _tabBarEl === 'function' ? _tabBarEl(this._jasperLeafId) : null;
    const live = bar?.querySelector(`.tab-active .${cls}`);
    if (live) return live;
    this._headerParts ||= {};
    if (!this._headerParts[cls]) {
      const el = this._headerParts[cls] = document.createElement('div');
      el.className = cls;
      this.tabHeaderEl.appendChild(el);
    }
    return this._headerParts[cls];
  }
  get tabHeaderInnerIconEl() { return this._tabHeaderPart('workspace-tab-header-inner-icon'); }
  get tabHeaderInnerTitleEl() { return this._tabHeaderPart('workspace-tab-header-inner-title'); }
  getEphemeralState() { return this.view?.getEphemeralState?.() || {}; }
  setEphemeralState(eState) { this.view?.setEphemeralState?.(eState); }
  get view() {
    if (this._view) return this._view;
    if (this._jasperLeafId && typeof findNodeById === 'function' && state?.workspace) {
      const jLeaf = findNodeById(state.workspace.root, this._jasperLeafId);
      const tab = jLeaf?.tabs?.find(t => t.id === jLeaf.activeTabId);
      if (tab?.type === 'md') {
        if (!this._cachedMdView) {
          this._cachedMdView = new MarkdownView(this, this._jasperLeafId);
        }
        return this._cachedMdView;
      }
      if (tab) {
        const v = new View(this);
        v.getViewType = () => window._toObsidianViewType?.(tab.type) || tab.type;
        v.getDisplayText = () => tab.title || tab.type;
        v.file = tab.path && this.app?.vault ? _heldFile(this.app.vault, tab.path) : null;
        // Homepage compares the file of every open canvas and base.
        v.getState = () => ({
          ...(tab.path ? { file: tab.path } : {}),
          ...(tab.type === 'base' && tab._baseView ? { viewName: tab._baseView } : {}),
        });
        return v;
      }
    }
    return new View(this);
  }
  set view(v) {
    this._view = v || null;
  }
  // Recorded only: Jasper has no linked-view groups.
  setGroup(group) { this.group = group; }
  // `pinned` is there only when set, as in Obsidian.
  getViewState() {
    const viewState = this._describeView();
    if (this.pinned) viewState.pinned = true;
    return viewState;
  }
  _describeView() {
    if (this._view) {
      return {
        type: this._view.getViewType(),
        state: typeof this._view.getState === 'function' ? this._view.getState() : (this._viewState.state || {}),
      };
    }
    if (this._jasperLeafId && typeof findNodeById === 'function' && state?.workspace) {
      const jLeaf = findNodeById(state.workspace.root, this._jasperLeafId);
      const tab = jLeaf?.tabs?.find(t => t.id === jLeaf.activeTabId);
      if (tab) {
        return {
          type: window._toObsidianViewType?.(tab.type) || tab.type,
          state: tab.type === 'md' || tab.type === 'base' ? this.view.getState() : { file: tab.path || null, ...(tab.viewState || {}) },
        };
      }
    }
    return { ...this._viewState };
  }
  async setViewState(viewState, eState) {
    if (!viewState || !viewState.type) return;
    this._viewState = { type: viewState.type, state: viewState.state || {} };
    if (typeof window._applyPluginViewState === 'function') {
      await window._applyPluginViewState(this, viewState, eState);
    }
    if (viewState.type === 'markdown') this._applyMode(viewState.state);
    if (typeof viewState.pinned === 'boolean') this.setPinned(viewState.pinned);
  }
  // Reading, live preview or source, for a note in a pane.
  _applyMode(viewState) {
    const tab = this._jasperTab();
    if (tab?.type !== 'md' || tab.path == null || !viewState?.mode) return;
    const reading = viewState.mode === 'preview';
    const source = typeof viewState.source === 'boolean' ? viewState.source : null;
    const same = !!tab.readingView === reading
      && (reading || source === null || typeof _tabIsSourceMode !== 'function' || _tabIsSourceMode(tab) === source);
    if (same) return;
    if (reading) tab._renderedHtml = null;
    tab.readingView = reading;
    if (!reading && source !== null) tab.sourceMode = source;
    if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(this._jasperLeafId);
    if (typeof updateViewModeStatus === 'function') updateViewModeStatus();
  }
  // Show a view the plugin built itself. Only for a leaf outside the panes
  // (Importer's template preview); a pane goes through its registered view.
  async open(view) {
    if (!view) return view;
    if (!this._isDetached()) {
      await this.setViewState({ type: view.getViewType(), state: view.getState?.() || {} });
      return this.view;
    }
    if (this._view && this._view !== view) this._view.unload?.();
    this._view = view;
    view.leaf = this;
    if (view instanceof MarkdownView) view._mountOwnEditor();
    this.containerEl.replaceChildren(view.containerEl);
    view.load?.();
    await view.onOpen?.();
    return view;
  }
  // Dataview: draw the view again, keeping the file and the state.
  async rebuildView() {
    const viewState = this.getViewState();
    if (viewState.type === 'markdown' && this._jasperTab()) {
      this._jasperTab()._renderedHtml = null;
      if (typeof renderEditorForActiveTab === 'function') renderEditorForActiveTab(this._jasperLeafId);
      return;
    }
    if (this._jasperLeafId) await window._unmountPluginViewInLeaf?.(this._jasperLeafId);
    await this.setViewState({ ...viewState, active: false });
  }
  // Jasper never defers loading a leaf's view (Obsidian 1.7.2+ API; Iconize
  // waits on it for the file explorer, bookmarks and outline leaves).
  get isDeferred() { return false; }
  loadIfDeferred() { return Promise.resolve(); }
  // Neither a Jasper pane nor a sidebar leaf: a plugin built it, usually in
  // its own WorkspaceSplit (Excalidraw's embedded notes).
  _isDetached() { return !this._jasperLeafId && !this._side; }
  async openFile(file, openState) {
    const path = typeof file === 'string' ? file : file?.path;
    if (!path) return;
    if (this._isDetached()) {
      await this._openFileDetached(file, path, openState);
      return;
    }
    // A sidebar leaf that shows a file view gets the file itself.
    if (this._side && this._view instanceof FileView) {
      await this._view._loadFile(file instanceof TFile ? file : _heldFile(this.app?.vault, path));
      return;
    }
    if (typeof openFileInEditor !== 'function') return;
    const eState = openState?.eState || {};
    const name = path.split('/').pop().replace(/\.md$/i, '');
    // eState.line counts from 0, the editor's lines from 1.
    await openFileInEditor(name, path, Number.isInteger(eState.line) ? eState.line + 1 : null,
      { leafId: this._jasperLeafId, active: openState?.active });
    if (eState.subpath) this._goToSubpath(path, String(eState.subpath).replace(/^#/, ''), openState.active === false);
  }
  // As a click on a [[Note#Heading]] link does (editor_ui.js openWikilink).
  _goToSubpath(path, subpath, keepFocus) {
    const jLeaf = this._jasperLeafId ? findNodeById(state.workspace.root, this._jasperLeafId) : null;
    const tab = jLeaf?.tabs.find(t => t.id === jLeaf.activeTabId);
    if (tab?.path !== path || tab.type !== 'md') return;
    if (tab.readingView) {
      tab._pendingSubpath = subpath;
      _scrollReadingSubpath(tab, jLeaf.id);
      return;
    }
    const line = _subpathLine(tab.content, subpath);
    if (line) _scrollEditorToLine(line, jLeaf.id, keepFocus);
  }
  // Load into this leaf, as Obsidian does for any leaf. Handing a detached
  // leaf's file to openFileInEditor replaced the note in the user's pane.
  async _openFileDetached(file, path, openState) {
    const vault = this.app?.vault;
    const f = file instanceof TFile ? file
      : (vault?.getAbstractFileByPath?.(path) || (typeof _heldFile === 'function' ? _heldFile(vault, path) : new TFile(vault, path)));
    if (this._view instanceof FileView) {
      await this._view._loadFile(f);
      return;
    }
    const ext = String(f.extension || '').toLowerCase();
    const type = ext === 'md' ? 'markdown' : (this.app?.viewRegistry?.getTypeByExtension?.(ext) || 'empty');
    this._viewState = { type, state: { ...(openState?.state || {}), file: f.path } };
    if (type === 'markdown') {
      const view = new MarkdownView(this);
      this._view = view;
      try { await view.onLoadFile(f); } catch (err) { console.warn('[plugins] detached leaf could not read', f.path, err); }
      return;
    }
    const view = new View(this);
    view.getViewType = () => type;
    view.getDisplayText = () => f.basename || f.name;
    view.file = f;
    this._view = view;
  }
  // Closes the tab this leaf shows (workspace_bridge.js _detachPluginLeaf),
  // which also runs the view's onClose + unload. A leaf in a plugin's own
  // split also leaves that split.
  detach() {
    if (typeof window._detachPluginLeaf === 'function' && window._detachPluginLeaf(this)) {
      this._view = null;
      return;
    }
    if (this._view && typeof this._view.unload === 'function') {
      try { this._view.unload(); } catch (_) {}
    }
    this._view = null;
    if (this.parent instanceof WorkspaceParent) this.parent.removeChild(this);
  }
  getDisplayText() { return this.view?.getDisplayText?.() || ''; }
  getIcon() { return this.view?.getIcon?.() || 'document'; }
  getRoot() {
    if (this.parent instanceof WorkspaceItem) return this.parent.getRoot();
    return this._side ? (this._side === 'left' ? this.app?.workspace?.leftSplit : this.app?.workspace?.rightSplit) : this.app?.workspace?.rootSplit;
  }
  getContainer() {
    if (this.parent instanceof WorkspaceItem) return this.parent.getContainer();
    return this.getRoot();
  }
}

// ── Workspace splits ────────────────────────────────────────────────────
// Obsidian's layout tree, for splits a plugin builds itself. Jasper's panes
// are its own tree (workspace/workspace.js) and are not WorkspaceItems; a
// leaf inserted here is detached from them (see WorkspaceLeaf.openFile).
// Excalidraw: `new WorkspaceSplit(ws, 'vertical')`, then `insertChild(0, leaf)`
// or `workspace.createLeafInParent(split, 0)`, and it appends the split's
// containerEl to its embeddable.

class WorkspaceItem extends Events {
  constructor(workspace) {
    super();
    this.workspace = workspace || null;
    this.parent = null;
    this.containerEl = document.createElement('div');
  }
  getRoot() { return this.parent instanceof WorkspaceItem ? this.parent.getRoot() : this; }
  getContainer() { return this.parent instanceof WorkspaceItem ? this.parent.getContainer() : this; }
}

class WorkspaceParent extends WorkspaceItem {
  constructor(workspace) {
    super(workspace);
    this.children = [];
  }
  insertChild(index, child, _resize) {
    if (!child) return;
    if (child.parent instanceof WorkspaceParent) child.parent.removeChild(child);
    const at = Math.max(0, Math.min(Number.isInteger(index) ? index : this.children.length, this.children.length));
    const next = this.children[at];
    this.children.splice(at, 0, child);
    child.parent = this;
    if (child.containerEl) this.containerEl.insertBefore(child.containerEl, next?.containerEl?.parentNode === this.containerEl ? next.containerEl : null);
  }
  removeChild(child, _resize) {
    const idx = this.children.indexOf(child);
    if (idx === -1) return;
    this.children.splice(idx, 1);
    child.parent = null;
    child.containerEl?.remove();
  }
}

class WorkspaceSplit extends WorkspaceParent {
  constructor(workspace, direction) {
    super(workspace);
    this.direction = direction === 'horizontal' ? 'horizontal' : 'vertical';
    this.containerEl.className = `workspace-split mod-${this.direction}`;
  }
}

// ── Canvas (the core plugin's internals) ────────────────────────────────
// Obsidian's internal Canvas, reduced to what plugins drive from outside a
// canvas view. Excalidraw's canvasNodeFactory shows an embedded note inside a
// drawing through `internalPlugins.plugins.canvas.views.canvas(leaf).canvas
// .createFileNode(...)`, then setFilePath, render, removeNode and detach.
// Jasper's own .canvas editor (src/js/canvas/) is separate. These nodes are
// read-only: isEditable() is false, so Excalidraw never starts editing one.

class CanvasFileNode {
  constructor(canvas, opts = {}) {
    this.canvas = canvas;
    this.app = canvas.app;
    this.id = 'node-' + Math.random().toString(36).slice(2, 10);
    const pos = opts.pos || {};
    const size = opts.size || {};
    this.x = Number(pos.x) || 0;
    this.y = Number(pos.y) || 0;
    this.width = Number(size.width) || 400;
    this.height = Number(size.height) || 400;
    this.isEditing = false;
    this.file = opts.file || null;
    this.subpath = opts.subpath || '';
    this.nodeEl = document.createElement('div');
    this.nodeEl.className = 'canvas-node';
    this.containerEl = this.nodeEl.appendChild(document.createElement('div'));
    this.containerEl.className = 'canvas-node-container';
    this.contentEl = this.containerEl.appendChild(document.createElement('div'));
    this.contentEl.className = 'canvas-node-content';
    this.contentBlockerEl = this.containerEl.appendChild(document.createElement('div'));
    this.contentBlockerEl.className = 'canvas-node-content-blocker';
    // Obsidian's file node child is the embed's Component; it owns what the
    // renderer registers, so detach() can unload it.
    this.child = new Component();
    this.child.containerEl = this.contentEl;
    this.child.editor = null;
    this.child.showPreview = () => {};
    this._renderGen = 0;
    this._pendingRender = null;
  }
  setFile(file, subpath) {
    this.file = file || null;
    this.subpath = subpath || '';
    this.render();
  }
  setFilePath(path, subpath) {
    const vault = this.app?.vault;
    const found = vault?.getAbstractFileByPath?.(path);
    if (found instanceof TFile) this.file = found;
    else if (!this.file || this.file.path !== path) this.file = typeof _heldFile === 'function' ? _heldFile(vault, path) : new TFile(vault, path);
    this.subpath = subpath || '';
  }
  isEditable() { return false; }
  startEditing() {}
  // Coalesced: createFileNode renders, and callers set the path and render
  // again in the same tick (Excalidraw); one read serves both.
  render() {
    if (!this._pendingRender) {
      this._pendingRender = Promise.resolve().then(() => {
        this._pendingRender = null;
        return this._render();
      }).catch(err => console.warn('[plugins] canvas node render failed', err));
    }
    return this._pendingRender;
  }
  async _render() {
    const gen = ++this._renderGen;
    const file = this.file;
    this.child.unload();
    this.contentEl.replaceChildren();
    if (!file) return;
    const isNote = String(file.extension || '').toLowerCase() === 'md';
    this.contentEl.classList.toggle('markdown-embed', isNote);
    let markdown;
    if (isNote) {
      const vault = this.app?.vault;
      const read = vault?.cachedRead || vault?.read;
      if (typeof read !== 'function') return;
      const text = String(await read.call(vault, file) ?? '');
      if (gen !== this._renderGen) return;
      markdown = this._noteSection(file, text);
    } else {
      // Media and PDFs go through the reading view's own embed handling.
      markdown = `![[${file.path}${this.subpath ? '#' + String(this.subpath).replace(/^#/, '') : ''}]]`;
    }
    const body = this.contentEl.appendChild(document.createElement('div'));
    body.className = 'markdown-preview-view markdown-rendered';
    this.child.load();
    await MarkdownRenderer.render(this.app, markdown, body, file.path, this.child);
  }
  // The heading or block the subpath names, else the body after frontmatter.
  _noteSection(file, text) {
    const sub = String(this.subpath || '').replace(/^#/, '');
    if (sub && typeof resolveSubpath === 'function') {
      const hit = resolveSubpath(this.app?.metadataCache?.getFileCache?.(file), sub);
      const start = hit?.start?.offset;
      if (Number.isInteger(start)) {
        const end = hit.end?.offset;
        return text.slice(start, Number.isInteger(end) ? end : text.length);
      }
    }
    const info = typeof getFrontMatterInfo === 'function' ? getFrontMatterInfo(text) : null;
    return info?.exists ? text.slice(info.contentStart) : text;
  }
  detach() {
    this._renderGen++;
    this.child.unload();
    this.canvas?.nodes?.delete(this.id);
    this.containerEl.remove();
    this.nodeEl.remove();
  }
}

class Canvas {
  constructor(view) {
    this.view = view;
    this.app = view?.app || window.__pluginApp || null;
    this.nodes = new Map();
    this.edges = new Map();
    this.readonly = false;
    this.wrapperEl = document.createElement('div');
    this.wrapperEl.className = 'canvas-wrapper';
  }
  createFileNode(opts = {}) {
    const node = new CanvasFileNode(this, opts);
    this.nodes.set(node.id, node);
    if (node.file) node.render();
    return node;
  }
  removeNode(node) {
    if (!node) return;
    this.nodes.delete(node.id);
    node.nodeEl?.remove();
  }
  setReadonly(readonly) { this.readonly = !!readonly; }
}

class CanvasView extends View {
  constructor(leaf) {
    super(leaf);
    this.canvas = new Canvas(this);
  }
  getViewType() { return 'canvas'; }
  getDisplayText() { return 'Canvas'; }
}
