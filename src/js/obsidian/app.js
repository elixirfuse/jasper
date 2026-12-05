/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/app.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Workspace / Leaf / Ribbon ─────────────────────────────────────────

class WorkspaceRibbon {
  constructor(side) {
    this._side = side;
    this._items = [];
  }
  addRibbonItemButton(pluginId, el) {
    el.dataset.pluginIcon = pluginId;
    const container = document.querySelector(
      this._side === 'left' ? '.workspace-sidedock-left' : '.workspace-sidedock-right'
    );
    if (container) {
      const ribbonArea = container.querySelector('.dock-ribbon') || container;
      ribbonArea.appendChild(el);
    }
    this._items.push({ pluginId, el });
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

// ── App singleton ───────────────────────────────────────────────────────

class App {
  constructor() {
    this.vault = new Vault(this);

    // Workspace: the per-window pane/leaf/tab tree.
    // Enhanced from the minimal stub to match Obsidian's workspace API
    // surface that plugins frequently call.
    const ws = this;
    this.workspace = {
      leftRibbon: new WorkspaceRibbon('left'),
      rightRibbon: new WorkspaceRibbon('right'),

      // Leaf iteration / lookup. Most plugins calling getLeavesOfType()
      // are view plugins (registerView) that need to find their own
      // view instances across all panes.
      getLeavesOfType(viewType) {
        if (typeof window._getLeavesOfType === 'function') {
          return window._getLeavesOfType(viewType) || [];
        }
        return [];
      },
      getRightLeaf(split) {
        if (typeof window._getRightLeaf === 'function') {
          return window._getRightLeaf(split);
        }
        return null;
      },
      getLeaf(mode) {
        if (typeof window._getLeaf === 'function') {
          return window._getLeaf(mode);
        }
        return null;
      },
      iterateRootLeaves(callback) {
        if (typeof window._iterateRootLeaves === 'function') {
          window._iterateRootLeaves(callback);
        }
      },
      iterateAllLeaves(callback) {
        if (typeof window._iterateAllLeaves === 'function') {
          window._iterateAllLeaves(callback);
        }
      },
      getActiveFile() {
        if (typeof window._getActiveFile === 'function') {
          return window._getActiveFile(ws);
        }
        return null;
      },
      getActiveViewOfType(type) {
        if (typeof window._getActiveViewOfType === 'function') {
          return window._getActiveViewOfType(type);
        }
        return null;
      },
      getActiveMarkdownView() {
        return this.getActiveViewOfType?.('markdown') || null;
      },

      // Layout readiness queue.
      _layoutReadyCallbacks: [],
      _layoutReady: false,
      onLayoutReady(callback) {
        if (this._layoutReady) {
          if (typeof callback === 'function') callback();
        } else {
          if (typeof callback === 'function') this._layoutReadyCallbacks.push(callback);
        }
      },
      _flushLayoutReady() {
        this._layoutReady = true;
        const queue = this._layoutReadyCallbacks.slice();
        this._layoutReadyCallbacks = [];
        for (const cb of queue) {
          try { cb(); } catch (err) {
            console.error('[plugins] onLayoutReady callback threw', err);
          }
        }
      },

      // Editor extension registration.
      _editorExtensions: [],
      registerEditorExtension(ext) {
        this._editorExtensions.push(ext);
      },
      unregisterEditorExtension(ext) {
        const idx = this._editorExtensions.indexOf(ext);
        if (idx !== -1) this._editorExtensions.splice(idx, 1);
      },

      // Editor suggest providers.
      editorSuggest: {
        _suggests: [],
        addSuggest(s) { if (s) this._suggests.push(s); },
        removeSuggest(s) {
          const idx = this._suggests.indexOf(s);
          if (idx !== -1) this._suggests.splice(idx, 1);
        },
      },

      // Hover link sources.
      hoverLinkSources: [],

      // Container element.
      get containerEl() {
        return document.querySelector('.workspace') || document.body;
      },
    };

    // Metadata cache: most commonly used plugin API surface after
    // vault.read(). Forward-compatible stubs delegate to Jasper's
    // metadata subsystem when available.
    this.metadataCache = {
      getCache(path) {
        if (typeof window._metadataGetCache === 'function') {
          return window._metadataGetCache(path);
        }
        return null;
      },
      getFileCache(file) {
        const path = typeof file === 'string' ? file : file?.path;
        return this.getCache(path);
      },
      getFirstLinkpathDest(linkpath, sourcePath) {
        if (typeof window._metadataResolveLink === 'function') {
          const resolved = window._metadataResolveLink(linkpath, sourcePath);
          if (resolved) return new TFile(ws.vault, resolved);
        }
        return null;
      },
      getBacklinksForFile(file) {
        const path = typeof file === 'string' ? file : file?.path;
        if (typeof window._metadataGetBacklinks === 'function') {
          return window._metadataGetBacklinks(path);
        }
        return { data: {} };
      },
      getLinks() { return {}; },
      getAllLinkResolutions() { return {}; },
      on() {},
      off() {},
    };

    // File manager: link generation, frontmatter processing.
    this.fileManager = {
      generateMarkdownLink(file, sourcePath, subpath, alias) {
        const name = file?.name || file?.path || '';
        const stem = name.replace(/\.md$/, '');
        return alias ? `[[${file.path}|${alias}]]` : `[[${stem}]]`;
      },
      processFrontMatter() {},
      promptForDeletion() { return Promise.resolve(true); },
    };

    // Set configDir on vault so plugins can find their data.json.
    this.vault.configDir = '.jasper';
    this.commands = {
      _map: Object.create(null),
      addCommand(cmd) {
        if (!cmd || !cmd.id) return;
        this._map[cmd.id] = cmd;
        // Register with Jasper's hotkey/command registry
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
      executeCommandById(id) {
        const cmd = this._map[id];
        if (cmd?.callback) {
          try { cmd.callback(); } catch (e) {
            console.error('[plugins] command callback threw', e);
          }
        }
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
      addSettingTab(tab) {
        this._tabs.push(tab);
      },
      removeSettingTab(tab) {
        const idx = this._tabs.indexOf(tab);
        if (idx !== -1) this._tabs.splice(idx, 1);
      },
      open(tab) {
        // Open settings panel to this tab
        if (typeof window.openSettings === 'function') {
          window.openSettings(tab?.id || 'plugin');
        }
      },
      openTabById(id) {
        this.open({ id });
      },
    };
    this.viewRegistry = {
      _views: {},
      registerView(type, viewCreator) {
        this._views[type] = viewCreator;
        if (typeof window.registerView === 'function') {
          window.registerView(type, viewCreator);
        }
      },
      unregisterView(type) {
        delete this._views[type];
      },
      getViewCreator(type) {
        return this._views[type];
      },
      _teardownAll() {
        this._views = {};
      },
    };
    this.markdownPostProcessors = [];
    // Community plugin manager facade (Obsidian app.plugins).
    this.plugins = {
      get plugins() {
        return typeof window._getLoadedPluginsMap === 'function' ? window._getLoadedPluginsMap() : {};
      },
      get enabledPlugins() {
        return new Set(typeof window._loadedPluginIds === 'function' ? window._loadedPluginIds() : []);
      },
      getPlugin(id) {
        return typeof window._getLoadedPlugin === 'function' ? window._getLoadedPlugin(id) : null;
      },
    };
    // Fields plugins may access; populated by the loader after construction.
    this.vaultName = '';
    this._fileList = [];
    this._resourceToken = '';
    this._vaultRoot = '';
  }

  // Called by the loader to sync the App's view of the world with Jasper's
  // current state. Called after vault open and on vault change.
  _syncFromJasper(vaultName, fileList, resourceToken, vaultRoot) {
    this.vaultName = vaultName || '';
    this._fileList = fileList || [];
    this._resourceToken = resourceToken || '';
    this._vaultRoot = vaultRoot || '';
  }

  // Full teardown: unloads every command, ribbon item, view, and post-
  // processor registered by plugins. Called on vault close.
  _teardownPluginRegistrations() {
    this.commands._teardownAll();
    this.workspace.leftRibbon._teardownAll();
    this.workspace.rightRibbon._teardownAll();
    this.viewRegistry._teardownAll();
    this.markdownPostProcessors.length = 0;
  }
}
