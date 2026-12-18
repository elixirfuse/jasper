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
  getDisplayText() { return this.file ? this.file.basename : 'No file'; }
  getState() { return { file: this.file?.path || null }; }
  async setState(state, result) {
    if (state && typeof state.file === 'string' && this.app?.vault) {
      const f = this.app.vault.getAbstractFileByPath(state.file);
      if (f instanceof TFile) await this.onLoadFile(f);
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
  async save() {
    if (!this.file || !this.app?.vault) return;
    await this.app.vault.modify(this.file, this.getViewData());
  }
  requestSave() {
    clearTimeout(this._saveTimer);
    this._saveTimer = setTimeout(() => { this.save().catch(() => {}); }, 500);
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
      this.data = text;
      this.setViewData(text, true);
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
      getScroll: () => 0,
      applyScroll: () => {},
    };
    this.currentMode = {
      getScroll: () => 0,
      applyScroll: () => {},
    };
  }
  getViewType() { return 'markdown'; }
  canAcceptExtension(ext) { return ext === 'md'; }
  _jasperTab() {
    if (!this._jasperLeafId || typeof findNodeById !== 'function' || !state?.workspace) return null;
    const jLeaf = findNodeById(state.workspace.root, this._jasperLeafId);
    return jLeaf ? jLeaf.tabs.find(t => t.id === jLeaf.activeTabId) : null;
  }
  get file() {
    const tab = this._jasperTab();
    if (tab?.path && this.app?.vault) {
      return new TFile(this.app.vault, tab.path);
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
    const tab = this._jasperTab();
    if (tab && typeof tab.content === 'string') return tab.content;
    return this.data || '';
  }
  setViewData(data, _clear) {
    const text = String(data ?? '');
    this.data = text;
    const tab = this._jasperTab();
    if (tab) {
      tab.content = text;
      tab._renderedHtml = null;
    }
    const handle = this._jasperLeafId && typeof getEditorHandle === 'function'
      ? getEditorHandle(this._jasperLeafId)
      : null;
    if (handle && typeof handle.setDoc === 'function') {
      handle.setDoc(text);
    } else if (tab?.readingView && this._jasperLeafId && typeof _showReadingView === 'function') {
      _showReadingView(tab, this._jasperLeafId);
    }
  }
  get editor() {
    if (!this._jasperLeafId || typeof getEditorHandle !== 'function') return this._standaloneEditor || null;
    const handle = getEditorHandle(this._jasperLeafId);
    if (!handle) return null;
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
  getDisplayText() {
    const f = this.file;
    if (f) return f.basename;
    return this._jasperTab()?.title || 'Untitled';
  }
  async save() {
    const tab = this._jasperTab();
    if (tab && this._jasperLeafId && typeof saveActiveTab === 'function') {
      tab.dirty = true;
      await saveActiveTab(tab.id, this._jasperLeafId);
      return;
    }
    return super.save();
  }
}

class WorkspaceLeaf {
  constructor(app, jasperLeafId, opts = {}) {
    this.app = app || window.__pluginApp || null;
    this.id = jasperLeafId || ('leaf-' + Math.random().toString(36).slice(2, 9));
    this._jasperLeafId = jasperLeafId || null;
    this._side = opts.side || null; // 'left' | 'right' | null (root)
    this._view = null;
    this._viewState = { type: 'empty', state: {} };
    this.parent = null;
    this.pinned = false;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'workspace-leaf';
    this.tabHeaderEl = document.createElement('div');
    this.tabHeaderEl.className = 'workspace-tab-header';
  }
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
        v.getViewType = () => tab.type;
        v.getDisplayText = () => tab.title || tab.type;
        v.file = tab.path && this.app?.vault ? new TFile(this.app.vault, tab.path) : null;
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
  getViewState() {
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
          type: tab.type === 'md' ? 'markdown' : tab.type,
          state: { file: tab.path || null, ...(tab.viewState || {}) },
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
  }
  async openFile(file, openState) {
    const path = typeof file === 'string' ? file : file?.path;
    if (!path) return;
    if (typeof openFileInEditor === 'function') {
      const name = path.split('/').pop().replace(/\.md$/i, '');
      openFileInEditor(name, path, openState?.eState?.line || null);
    } else if (this._view instanceof FileView) {
      await this._view.onLoadFile(file instanceof TFile ? file : new TFile(this.app?.vault, path));
    }
  }
  // Closes the tab this leaf shows (workspace_bridge.js _detachPluginLeaf),
  // which also runs the view's onClose + unload.
  detach() {
    if (typeof window._detachPluginLeaf === 'function' && window._detachPluginLeaf(this)) {
      this._view = null;
      return;
    }
    if (this._view && typeof this._view.unload === 'function') {
      try { this._view.unload(); } catch (_) {}
    }
    this._view = null;
  }
  getDisplayText() { return this.view?.getDisplayText?.() || ''; }
  getIcon() { return this.view?.getIcon?.() || 'document'; }
  getRoot() { return this._side ? (this._side === 'left' ? this.app?.workspace?.leftSplit : this.app?.workspace?.rightSplit) : this.app?.workspace?.rootSplit; }
  getContainer() { return this.getRoot(); }
  setPinned(pinned) { this.pinned = !!pinned; }
}
