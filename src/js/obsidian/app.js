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
    // Jasper has one rail (index.html `#ribbon .ribbon-icons`); there is no
    // right ribbon, so right-ribbon items are tracked but not mounted.
    const container = this._side === 'left'
      ? document.querySelector('#ribbon .ribbon-icons')
      : null;
    if (container) container.appendChild(el);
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

class Workspace extends Events {
  constructor(app) {
    super();
    this._app = app;
    this.leftRibbon = new WorkspaceRibbon('left');
    this.rightRibbon = new WorkspaceRibbon('right');
    this._layoutReadyCallbacks = [];
    this._layoutReady = false;
    this._editorExtensions = [];
    this.editorSuggest = {
      _suggests: [],
      addSuggest(s) { if (s) this._suggests.push(s); },
      removeSuggest(s) {
        const idx = this._suggests.indexOf(s);
        if (idx !== -1) this._suggests.splice(idx, 1);
      },
    };
    this.hoverLinkSources = [];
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
  getLeaf(mode) {
    if (typeof window._getLeaf === 'function') {
      return window._getLeaf(mode);
    }
    return null;
  }
  iterateRootLeaves(callback) {
    if (typeof window._iterateRootLeaves === 'function') {
      window._iterateRootLeaves(callback);
    }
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
  getActiveViewOfType(type) {
    if (typeof window._getActiveViewOfType === 'function') {
      return window._getActiveViewOfType(type);
    }
    return null;
  }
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
  }
  unregisterEditorExtension(ext) {
    const idx = this._editorExtensions.indexOf(ext);
    if (idx !== -1) this._editorExtensions.splice(idx, 1);
  }
  get containerEl() {
    return document.querySelector('.workspace') || document.body;
  }
}

class App {
  constructor() {
    this.vault = new Vault(this);

    // Workspace extends Events so workspace.on('property-menu', ...) /
    // registerEvent() work identically to Obsidian 1.16+.
    const ws = this;
    this.workspace = new Workspace(this);

    // Metadata cache extends Events and delegates to Jasper's metadata
    // subsystem when available.
    this.metadataCache = Object.assign(new Events(), {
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
    });

    // In-memory plugin-registered property types (Obsidian 1.16+; never written
    // to types.json; null-prototype avoids __proto__/constructor collisions).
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
    };

    // File manager: link generation, note creation, trashing, frontmatter.
    this.fileManager = {
      generateMarkdownLink(file, sourcePath, subpath, alias) {
        const name = file?.name || file?.path || '';
        const stem = name.replace(/\.md$/, '');
        return alias ? `[[${file.path}|${alias}]]` : `[[${stem}]]`;
      },
      async createNewNote(folder, filename = 'Untitled', content = '') {
        const rawDir = typeof folder === 'string' ? folder : (folder?.path || '');
        const dir = rawDir === '/' ? '' : rawDir.replace(/^\/+|\/+$/g, '');
        const base = String(filename || 'Untitled').trim() || 'Untitled';
        const fileWithExt = /\.[a-z0-9]+$/i.test(base) ? base : `${base}.md`;
        const joined = dir ? `${dir}/${fileWithExt}` : fileWithExt;
        const rel = typeof normalizePath === 'function' ? normalizePath(joined) : joined.replace(/\/+/g, '/');
        return await ws.vault.create(rel, content);
      },
      async trashFile(file) {
        // delete_mode is per-vault (state.vaultConfig); Rust default is 'system'.
        const mode = (typeof state !== 'undefined' && state?.vaultConfig?.delete_mode) || 'system';
        const useSystem = mode !== 'trash';
        try {
          await ws.vault.trash(file, useSystem);
          return true;
        } catch (_) {
          return false;
        }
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
      // Obsidian semantics: `callback` runs unconditionally; `checkCallback`
      // is asked checking=true for availability and runs with checking=false.
      // `editorCallback`/`editorCheckCallback` need an Editor shim Jasper lacks.
      isCommandAvailable(id) {
        const cmd = this._map[id];
        if (!cmd) return false;
        if (typeof cmd.checkCallback === 'function') {
          try { return !!cmd.checkCallback(true); } catch (_) { return false; }
        }
        return typeof cmd.callback === 'function';
      },
      executeCommandById(id) {
        const cmd = this._map[id];
        if (!cmd) return false;
        try {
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
    this._propertyTypes = Object.create(null);
    this.markdownPostProcessors.length = 0;
  }
}
