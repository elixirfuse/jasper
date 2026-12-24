/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/file_explorer.js
   Obsidian's `file-explorer` leaf over Jasper's file tree (ui/file_tree.js).
   Iconize puts an icon into a row through `view.fileItems[path]`, once: in
   Obsidian a row's element lives as long as its file. Jasper draws the tree
   anew each time, so what plugins added to a row is carried to the next one.
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  // What renderFileTree itself puts into a row; anything else is a plugin's.
  const OWN = '.nav-folder-icons, .nav-file-icon, .tree-item-inner';
  const _rows = new Map();     // path -> the row on screen
  const _holders = new Map();  // path -> stand-in for a row the tree does not show

  const _innerOf = row => row.querySelector(':scope > .tree-item-inner');

  function _holderFor(path) {
    let holder = _holders.get(path);
    if (!holder) {
      holder = document.createElement('div');
      holder.dataset.path = path;
      holder.appendChild(document.createElement('span')).className = 'tree-item-inner';
      _holders.set(path, holder);
    }
    return holder;
  }

  // Each added element keeps its side of the name.
  function _moveAdded(from, to) {
    const fromInner = _innerOf(from);
    const toInner = _innerOf(to);
    for (const el of [...from.children].filter(c => !c.matches(OWN))) {
      const before = fromInner && (el.compareDocumentPosition(fromInner) & Node.DOCUMENT_POSITION_FOLLOWING);
      to.insertBefore(el, before ? toInner : null);
    }
  }

  const _hasAdded = row => [...row.children].some(c => !c.matches(OWN));

  // renderFileTree calls these two around a redraw.
  window._keepTreeAdditions = function () {
    for (const [path, row] of _rows) if (_hasAdded(row)) _moveAdded(row, _holderFor(path));
    _rows.clear();
  };

  window._restoreTreeAdditions = function (tree) {
    for (const row of tree.querySelectorAll(':scope > .file-item')) {
      const path = row.dataset.path;
      _rows.set(path, row);
      const holder = _holders.get(path);
      if (!holder) continue;
      _moveAdded(holder, row);
      _holders.delete(path);
    }
    // A deleted file's icon must not turn up on a later file of that name.
    const vault = window.__pluginApp?.vault;
    for (const path of _holders.keys()) if (!vault?.getAbstractFileByPath(path)) _holders.delete(path);
  };

  // Before plugins hear of a rename: they look the row up by its new path.
  window._renameTreeAdditions = function (oldPath, newPath) {
    for (const map of [_rows, _holders]) {
      for (const [path, el] of [...map]) {
        if (path !== oldPath && !path.startsWith(oldPath + '/')) continue;
        const to = newPath + path.slice(oldPath.length);
        map.delete(path);
        map.set(to, el);
        el.dataset.path = to;
      }
    }
  };

  window._dropTreeAdditions = function () {
    _holders.clear();
    for (const row of _rows.values()) {
      for (const el of [...row.children]) if (!el.matches(OWN)) el.remove();
    }
  };

  // Built on demand: a vault can hold thousands of files, and most plugins
  // read the few rows they decorate.
  function _fileItem(file) {
    const row = () => _rows.get(file.path) || _holderFor(file.path);
    return {
      file,
      get el() { return row(); },
      get selfEl() { return row(); },
      get titleEl() { return row(); },
      get innerEl() { return _innerOf(row()); },
      get titleInnerEl() { return _innerOf(row()); },
    };
  }

  function _fileItems(vault) {
    const itemAt = path => {
      const file = typeof path === 'string' && path ? vault.getAbstractFileByPath(path) : null;
      return file && file.path === path ? _fileItem(file) : undefined;
    };
    return new Proxy({}, {
      get: (_t, path) => itemAt(path),
      has: (_t, path) => itemAt(path) !== undefined,
      ownKeys: () => vault.getAllLoadedFiles().map(f => f.path).filter(p => p && p !== '/'),
      getOwnPropertyDescriptor(_t, path) {
        const value = itemAt(path);
        return value && { value, enumerable: true, configurable: true, writable: false };
      },
    });
  }

  function _showFilesPanel() {
    if (state.leftPanelOpen && state.activePanel === 'file-explorer') return;
    document.querySelector('.header-icon[data-panel="file-explorer"]')?.click();
  }

  class FileExplorerView extends View {
    constructor(leaf) {
      super(leaf);
      this.containerEl = document.getElementById('panel-file-explorer') || this.containerEl;
      this.icon = 'folder-closed';
      this.fileItems = _fileItems(this.app.vault);
    }
    getViewType() { return 'file-explorer'; }
    getDisplayText() { return I18n.t('header.files'); }
    revealInFolder(file) {
      if (!file?.path) return;
      _showFilesPanel();
      if (_openTreeFoldersAbove(file.path)) renderFileTree();
      _rows.get(file.path)?.scrollIntoView({ block: 'nearest' });
    }
  }

  // Jasper's own panel: a plugin can show it, not close it or put another view in it.
  class FileExplorerLeaf extends WorkspaceLeaf {
    constructor(app) {
      super(app, null, { side: 'left' });
      this._view = new FileExplorerView(this);
    }
    detach() {}
    async setViewState(viewState) { if (viewState?.active) _showFilesPanel(); }
  }

  // Null while the Files core plugin is off, as in Obsidian.
  window._fileExplorerLeaf = function (app) {
    if (!app?.internalPlugins?.getPluginById('file-explorer')?.enabled) return null;
    return (app.workspace._fileExplorer ||= new FileExplorerLeaf(app));
  };

  window._revealFileExplorer = function (leaf) {
    if (!(leaf instanceof FileExplorerLeaf)) return false;
    _showFilesPanel();
    return true;
  };
})();
