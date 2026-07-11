/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian.js
   Obsidian API shim: the module returned by `require('obsidian')` inside
   a plugin's main.js. Mirrors the TS signatures from TODO.md §11's
   collapsed appendix closely enough that plugins written for Obsidian's
   API surface compile/run without modification.

   Classes that are identical to Jasper's (Component, Plugin) are
   re-exported from plugins.js via the global registry (they're already
   attached to `window` so the loader can refer to them directly).

   The `App` singleton provided to each plugin's constructor is wired
   to Jasper's real UI primitives (workspace, commands, file tree, etc.)
   so `addRibbonIcon()` actually renders a ribbon icon and
   `addCommand()` actually registers a command in the hotkey registry.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Component and Plugin are defined globally by plugins.js (which loads first
// in index.html). These references capture the global bindings so the
// obsidian module object can re-export them without re-declaring.
// Plugin code accesses them through require('obsidian') which returns the
// module object below.

// ── Events ────────────────────────────────────────────────────────────

class Events {
  constructor() {
    this._listeners = {};
  }
  on(name, callback, ctx) {
    (this._listeners[name] ||= []).push({ callback, ctx });
  }
  off(name, callback) {
    const list = this._listeners[name];
    if (!list) return;
    const idx = list.findIndex(e => e.callback === callback);
    if (idx !== -1) list.splice(idx, 1);
  }
  trigger(name, ...args) {
    const list = this._listeners[name];
    if (!list) return;
    for (const e of list.slice()) {
      e.callback.apply(e.ctx, args);
    }
  }
  tryTrigger(evt, ...args) {
    this.trigger(evt, ...args);
  }
}

// ── Notice ─────────────────────────────────────────────────────────────

function Notice(message, timeoutMs) {
  // Simple toast via the existing modals system if available, else console.
  if (typeof window._showNotice === 'function') {
    window._showNotice(message, timeoutMs || 5000);
  } else {
    console.log('[notice]', message);
  }
}

// ── TAbstractFile / TFile / TFolder ────────────────────────────────────

class TAbstractFile {
  constructor(vault, path) {
    this.vault = vault;
    this.path = path;
    this.name = path.split('/').pop() || '';
    this.parent = null;
    this.stat = { ctime: 0, mtime: 0, size: 0 };
  }
  getParentPrefix() {
    const idx = this.path.lastIndexOf('/');
    return idx === -1 ? '' : this.path.slice(0, idx + 1);
  }
}

class TFile extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    const dot = this.name.lastIndexOf('.');
    this.extension = dot === -1 ? '' : this.name.slice(dot + 1);
    this.basename = dot === -1 ? this.name : this.name.slice(0, dot);
  }
}

class TFolder extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    this.children = [];
  }
  isRoot() { return this.path === '' || this.path === '/'; }
}

// ── Vault ──────────────────────────────────────────────────────────────

class Vault extends Events {
  constructor(app) {
    super();
    this.app = app;
  }
  getName() {
    return this.app.vaultName || '';
  }
  getRoot() {
    const root = new TFolder(this, '/');
    root.children = (this.app._fileList || []).map(p => {
      if (p.endsWith('/')) {
        const f = new TFolder(this, p);
        f.parent = root;
        return f;
      }
      const f = new TFile(this, p);
      f.parent = root;
      return f;
    });
    return root;
  }
  getAbstractFileByPath(path) {
    const list = this.app._fileList || [];
    if (list.includes(path)) return new TFile(this, path);
    const dir = path.endsWith('/') ? path : path + '/';
    if (list.some(p => p.startsWith(dir))) return new TFolder(this, path);
    return null;
  }
  getFileByPath(path) {
    const list = this.app._fileList || [];
    if (list.includes(path)) return new TFile(this, path);
    return null;
  }
  getFolderByPath(path) {
    const dir = path.endsWith('/') ? path : path + '/';
    const list = this.app._fileList || [];
    if (list.some(p => p.startsWith(dir))) return new TFolder(this, path);
    return null;
  }
  recurseChildren(root, callback) {
    for (const child of root.children) {
      callback(child);
      if (child instanceof TFolder) this.recurseChildren(child, callback);
    }
  }
  getMarkdownFiles() {
    return (this.app._fileList || [])
      .filter(p => p.endsWith('.md'))
      .map(p => new TFile(this, p));
  }
  getAllFiles() {
    return (this.app._fileList || [])
      .filter(p => !p.endsWith('/'))
      .map(p => new TFile(this, p));
  }
  // NOTE: every Vault mutation routes through the `api.*` wrappers
  // (api_io.js) — NOT raw invokeApi. Two parallel invoke surfaces (the shim
  // calling invoke('rename_file', ...) while the real wrapper calls
  // invoke('rename_entry', ...)) is how the original shim ended up calling
  // non-existent commands (rename_file, delete_trash, read_binary,
  // write_binary) and sending wrong arg names (content vs contents). Routing
  // through api.* gives one source of truth for command names and arg shapes.
  // The `options.mtime` param is intentionally dropped: the api wrappers
  // don't accept it, and birthtime/mtime is handled separately on the backend
  // (EH-0011's set_modified path). Passing it through here would re-introduce
  // the arg-shape divergence the wrapper consolidation fixed.
  async create(path, data, options) {
    await api.createNote(path, data);
    return new TFile(this, path);
  }
  async createBinary(path, data, options) {
    // Raw IPC body (not a JSON int-array) — api.createAttachment sends the
    // bytes as a raw body + percent-encoded rel header, avoiding the ~4×
    // serialization blowup Array.from(bytes) would impose on a multi-MB write.
    await api.createAttachment(path, new Uint8Array(data));
    return new TFile(this, path);
  }
  async createFolder(path) {
    await api.createFolder(path);
    const dir = path.endsWith('/') ? path : path + '/';
    return new TFolder(this, dir);
  }
  async read(file) {
    return await api.readFile(file.path);
  }
  async readBinary(file) {
    const bytes = await api.readFileBinary(file.path);
    return bytes.buffer;
  }
  cachedRead(file) { return this.read(file); }
  async modify(file, data, options) {
    await api.writeFile(file.path, data);
  }
  async modifyBinary(file, data, options) {
    await api.writeFileBinary(file.path, new Uint8Array(data));
  }
  async append(file, data, options) {
    const existing = await this.read(file);
    await this.modify(file, existing + data, options);
  }
  async process(file, fn, options) {
    const existing = await this.read(file);
    const result = fn(existing);
    await this.modify(file, result, options);
    return result;
  }
  async delete(file, permanent) {
    await api.deleteEntry(file.path, permanent ? 'permanent' : 'trash');
  }
  async trash(file, system) {
    await api.deleteEntry(file.path, 'trash');
  }
  async rename(file, newPath) {
    await api.renameEntry(file.path, newPath, true);
  }
  async copy(file) {
    const data = await this.read(file);
    const newPath = file.path.replace(/(\.\w+)$/, ' (copy)$1');
    return await this.create(newPath, data);
  }
  getResourcePath(file) {
    const token = this.app._resourceToken || '';
    const vaultRoot = this.app._vaultRoot || '';
    return `jasper-vault://${token}${vaultRoot}/${file.path}`;
  }
}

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
  removeRibbonItemButton(pluginId) {
    const idx = this._items.findIndex(i => i.pluginId === pluginId);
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
      _map: {},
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
        this._map = {};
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

// ── Setting / SettingTab ────────────────────────────────────────────────

class SettingTab {
  constructor(app, plugin) {
    this.app = app;
    this.plugin = plugin;
    this.containerEl = document.createElement('div');
  }
  get id() { return this.plugin?.manifest?.id || 'plugin-settings'; }
  get name() { return this.plugin?.manifest?.name || 'Plugin'; }
  display() {}
  hide() {}
}

class Setting {
  constructor(containerEl) {
    this.containerEl = containerEl;
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'settings-item';
    this.infoEl = document.createElement('div');
    this.infoEl.className = 'settings-item-info';
    this.controlEl = document.createElement('div');
    this.controlEl.className = 'settings-item-control';
    this.settingEl.appendChild(this.infoEl);
    this.settingEl.appendChild(this.controlEl);
    containerEl.appendChild(this.settingEl);
  }
  setName(name) {
    const label = document.createElement('div');
    label.className = 'settings-item-label';
    label.textContent = name;
    this.infoEl.appendChild(label);
    return this;
  }
  setDesc(desc) {
    const el = document.createElement('div');
    el.className = 'settings-item-desc';
    el.textContent = desc;
    this.infoEl.appendChild(el);
    return this;
  }
  setTooltip(tip) {
    this.settingEl.title = tip;
    return this;
  }
  addText(cb) {
    const input = document.createElement('input');
    input.type = 'text';
    input.className = 'settings-input';
    this.controlEl.appendChild(input);
    cb(new TextComponent(input));
    return this;
  }
  addTextArea(cb) {
    const ta = document.createElement('textarea');
    ta.className = 'settings-textarea';
    this.controlEl.appendChild(ta);
    cb(new TextAreaComponent(ta));
    return this;
  }
  addToggle(cb) {
    const label = document.createElement('label');
    label.className = 'toggle';
    const input = document.createElement('input');
    input.type = 'checkbox';
    const track = document.createElement('span');
    track.className = 'toggle-track';
    const knob = document.createElement('span');
    knob.className = 'toggle-knob';
    label.appendChild(input);
    label.appendChild(track);
    label.appendChild(knob);
    this.controlEl.appendChild(label);
    cb(new ToggleComponent(input));
    return this;
  }
  addDropdown(cb) {
    const select = document.createElement('select');
    select.className = 'settings-select';
    this.controlEl.appendChild(select);
    cb(new DropdownComponent(select));
    return this;
  }
  addButton(cb) {
    const btn = document.createElement('button');
    btn.className = 'settings-btn';
    this.controlEl.appendChild(btn);
    cb(new ButtonComponent(btn));
    return this;
  }
  addSlider(cb) {
    const input = document.createElement('input');
    input.type = 'range';
    this.controlEl.appendChild(input);
    cb(new SliderComponent(input));
    return this;
  }
  addColorPicker(cb) {
    const input = document.createElement('input');
    input.type = 'color';
    this.controlEl.appendChild(input);
    cb(new ColorComponent(input));
    return this;
  }
}

class TextComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  setPlaceholder(p) { this.inputEl.placeholder = p; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class TextAreaComponent extends TextComponent {
  constructor(inputEl) {
    super(inputEl);
    this.inputEl = inputEl;
  }
}

class ToggleComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return this.inputEl.checked; }
  setValue(v) { this.inputEl.checked = !!v; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('change', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class DropdownComponent {
  constructor(selectEl) {
    this.selectEl = selectEl;
  }
  getValue() { return this.selectEl.value; }
  setValue(v) { this.selectEl.value = v; return this; }
  addOption(value, display) {
    const opt = document.createElement('option');
    opt.value = value;
    opt.textContent = display;
    this.selectEl.appendChild(opt);
    return this;
  }
  addOptions(options) {
    for (const [value, display] of Object.entries(options)) {
      this.addOption(value, display);
    }
    return this;
  }
  onChange(cb) {
    this.selectEl.addEventListener('change', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class ButtonComponent {
  constructor(buttonEl) {
    this.buttonEl = buttonEl;
  }
  setButtonText(text) { this.buttonEl.textContent = text; return this; }
  setCta() { this.buttonEl.classList.add('primary'); return this; }
  setWarning() { this.buttonEl.style.color = 'var(--warning)'; return this; }
  onClick(cb) {
    this.buttonEl.addEventListener('click', cb);
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SliderComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return Number(this.inputEl.value); }
  setValue(v) { this.inputEl.value = v; return this; }
  setLimits(min, max, step) {
    this.inputEl.min = min;
    this.inputEl.max = max;
    this.inputEl.step = step || '1';
    return this;
  }
  setDynamicTooltip() { return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class ColorComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

// ── Utility functions ──────────────────────────────────────────────────

function normalizePath(path) {
  if (!path) return '';
  let p = path.replace(/\/+/g, '/');
  if (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  return p;
}

// Plugin network access: requestUrl gives a plugin raw fetch(). It is governed
// by the webview's CSP `connect-src` directive in tauri.conf.json — a host not
// listed there will fail silently from the plugin's perspective. This is the
// documented policy (see plugin_loader.js's security-model comment): we do NOT
// proxy or allow-list here; tightening network access is a CSP change. On
// failure we log a diagnosable message so a plugin dev isn't left guessing why
// a fetch returned no response. Combined with the consent gate (#1), a plugin
// must be per-device trusted before its code (and thus requestUrl) runs at all.
async function requestUrl(opts) {
  let resp;
  try {
    resp = await fetch(opts.url, {
      method: opts.method || 'GET',
      headers: opts.headers || {},
      body: opts.body || undefined,
    });
  } catch (err) {
    console.warn(
      `[plugins] requestUrl to ${opts.url} failed — plugin network access is ` +
      `governed by CSP connect-src in tauri.conf.json`,
      err
    );
    throw err;
  }
  const text = await resp.text();
  let json;
  try { json = JSON.parse(text); } catch (_) { json = null; }
  return { status: resp.status, text, json };
}

async function request(opts) { return requestUrl(opts); }

function debounce(fn, timeout, immediate) {
  let timer;
  const debounced = function (...args) {
    const callNow = immediate && !timer;
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = null;
      if (!immediate) fn.apply(this, args);
    }, timeout);
    if (callNow) fn.apply(this, args);
  };
  debounced.cancel = () => { clearTimeout(timer); timer = null; };
  return debounced;
}

// ── Markdown / frontmatter utilities ───────────────────────────────────

class MarkdownRenderer {
  static renderMarkdown(markdown, el, sourcePath, component) {
    // Forward-compatible stub: delegates to Jasper's render pipeline
    // when available, otherwise renders plain text.
    if (typeof window._renderMarkdown === 'function') {
      return window._renderMarkdown(markdown, el, sourcePath, component);
    }
    el.innerHTML = window.DOMPurify
      ? DOMPurify.sanitize(markdown.replace(/</g, '&lt;'))
      : markdown.replace(/</g, '&lt;');
    return Promise.resolve();
  }
}

class MarkdownPreviewRenderer {
  static createCodeBlockPostProcessor(language, handler) {
    return (el, ctx) => {
      const blocks = el.querySelectorAll(`code.language-${language}`);
      blocks.forEach((block) => handler(block.textContent, block, ctx));
    };
  }
}

function getFrontMatterInfo(contents) {
  if (!contents) return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  const lines = contents.split('\n');
  if (lines[0]?.trim() !== '---') return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  let endLine = -1;
  let offset = lines[0].length + 1;
  for (let i = 1; i < lines.length; i++) {
    if (lines[i].trim() === '---') { endLine = i; break; }
    offset += lines[i].length + 1;
  }
  if (endLine === -1) return { exists: false, frontmatterPosition: null,
    contentStart: { line: 0, col: 0, offset: 0, loc: { line: 0, col: 0, offset: 0 } },
    from: 0, to: 0, frontmatter: '' };
  const toEnd = offset + lines[endLine].length + 1;
  const totalOffset = contents.split('\n').slice(0, endLine + 1).join('\n').length;
  const contentOffset = totalOffset + 1;
  return {
    exists: true,
    frontmatterPosition: { start: { line: 1, col: 0, offset: 4 }, end: { line: endLine + 1, col: 0, offset: toEnd - 1 } },
    contentStart: { line: endLine + 2, col: 0, offset: contentOffset, loc: { line: endLine + 2, col: 0, offset: contentOffset } },
    from: 0, to: totalOffset,
    frontmatter: contents.slice(4, totalOffset).replace(/---\s*$/, '').trim(),
  };
}

function parseFrontMatterEntries(contents) {
  const info = getFrontMatterInfo(contents);
  if (!info.exists || !info.frontmatter) return [];
  const entries = [];
  const fm = info.frontmatter;
  const lines = fm.split('\n');
  for (const line of lines) {
    const m = line.match(/^([\w_-]+)\s*:\s*(.*)$/);
    if (m) entries.push([m[1], m[2].trim()]);
  }
  return entries;
}

function parseFrontMatterAliases(frontmatter) {
  const aliases = frontmatter?.aliases || frontmatter?.alias;
  if (!aliases) return [];
  if (Array.isArray(aliases)) return aliases;
  return String(aliases).split(',').map(s => s.trim());
}

// ── Fuzzy search ───────────────────────────────────────────────────────

function prepareFuzzySearch(query) {
  const q = query.toLowerCase();
  return (text) => {
    if (!text) return null;
    const t = text.toLowerCase();
    let qi = 0;
    let score = 0;
    for (let i = 0; i < t.length && qi < q.length; i++) {
      if (t[i] === q[qi]) {
        score += qi === i ? 2 : 1;
        qi++;
      }
    }
    if (qi < q.length) return null;
    return { score, matched: true };
  };
}

function sortSearchResults(results) {
  return results.sort((a, b) => (b.score || 0) - (a.score || 0));
}

// ── Keymap / keyboard utilities ───────────────────────────────────────

const Keymap = {
  isModEvent(evt) {
    return (evt.metaKey || evt.ctrlKey);
  },
  isModifier(evt, mod) {
    if (mod === 'Mod') return this.isModEvent(evt);
    if (mod === 'Ctrl') return evt.ctrlKey;
    if (mod === 'Meta') return evt.metaKey;
    if (mod === 'Alt') return evt.altKey;
    if (mod === 'Shift') return evt.shiftKey;
    return false;
  },
  interpret(evt) {
    let chord = '';
    if (evt.ctrlKey || evt.metaKey) chord += 'Mod+';
    if (evt.altKey) chord += 'Alt+';
    if (evt.shiftKey) chord += 'Shift+';
    chord += evt.key;
    return chord;
  },
  isEventInsideInput(evt) {
    const tag = evt.target?.tagName || '';
    return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
  },
  getModifiers(evt) {
    return {
      mod: evt.metaKey || evt.ctrlKey,
      ctrl: evt.ctrlKey,
      meta: evt.metaKey,
      alt: evt.altKey,
      shift: evt.shiftKey,
    };
  },
};

class Scope {
  constructor(parent) {
    this._parent = parent;
    this._keys = [];
    this._callbacks = {};
  }
  register(keys, type, callback) {
    this._keys.push({ keys, type, callback });
  }
  unregister(eventRef) {
    const idx = this._keys.indexOf(eventRef);
    if (idx !== -1) this._keys.splice(idx, 1);
  }
}

// ── UI components ──────────────────────────────────────────────────────

class Modal {
  constructor(app) {
    this.app = app;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'modal-container plugin-modal';
    this.shouldRestoreSelection = false;
  }
  open() {
    document.body.appendChild(this.containerEl);
    this.onOpen();
  }
  close() {
    this.containerEl.remove();
    this.onClose();
  }
  onOpen() {}
  onClose() {}
}

class FuzzySuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
  }
  getItems() { return []; }
  getItemText(item) { return item; }
  onChooseItem(item) {}
}

class SuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
  }
  getSuggestions(query) { return []; }
  renderSuggestion(value, el) { el.textContent = value; }
  onChooseSuggestion(item) {}
}

class Menu {
  constructor() {
    this._items = [];
  }
  addItem(cb) {
    const item = {
      setTitle(title) { this.title = title; return this; },
      setIcon(icon) { this.icon = icon; return this; },
      setActive(active) { this.active = active; return this; },
      setChecked(checked) { this.checked = checked; return this; },
      setDisabled(disabled) { this.disabled = disabled; return this; },
      setSection(section) { this.section = section; return this; },
      onClick(callback) { this.onClick = callback; return this; },
      setSubmenu() { return this; },
    };
    cb(item);
    this._items.push(item);
    return this;
  }
  addSeparator() { this._items.push({ isSeparator: true }); return this; }
  showAtPosition(pos) {
    // Stub: real impl creates a context menu div. For now, log.
    console.log('[menu]', this._items);
  }
  showAtMouseEvent(evt) { this.showAtPosition({ x: evt.clientX, y: evt.clientY }); }
  hide() {}
}

// ── Type stubs ─────────────────────────────────────────────────────────

class Pos {
  constructor(line, ch) { this.line = line || 0; this.ch = ch || 0; }
}

const Loc = { line: 0, col: 0, offset: 0 };

class FileSystemAdapter {
  constructor(app) { this.app = app; }
  getName() { return 'jasper-fs'; }
  getFilePath(file, internal) { return file?.path || ''; }
  getFullPath(path) { return path; }
  getResourcePath(path) { return path; }
  async read(path) { return this.app.vault.read(new TFile(this.app.vault, path)); }
  async readBinary(path) { return this.app.vault.readBinary(new TFile(this.app.vault, path)); }
  async write(path, data) { return this.app.vault.modify(new TFile(this.app.vault, path), data); }
  async exists(path) {
    try { await this.app.vault.read(new TFile(this.app.vault, path)); return true; }
    catch (_) { return false; }
  }
  async list(path) {
    const dir = path.endsWith('/') ? path : path + '/';
    const all = (this.app._fileList || []).filter(p => p.startsWith(dir));
    return { files: all.filter(p => !p.endsWith('/')), folders: [] };
  }
}

// ── Icon utilities ─────────────────────────────────────────────────────

const _iconRegistry = {};

function addIcon(iconId, svgContent) {
  _iconRegistry[iconId] = svgContent;
}

function getIcon(iconId) {
  return _iconRegistry[iconId] || '';
}

function setIcon(parentEl, iconId) {
  if (!parentEl) return;
  const svg = _iconRegistry[iconId];
  if (svg) {
    parentEl.innerHTML = svg;
  } else {
    parentEl.empty?.();
  }
}

// ── Exported module object ──────────────────────────────────────────────

const obsidian = {
  // Base classes (referenced via window — plugins.js defines them globally)
  Component: window.Component,
  Plugin: window.Plugin,
  App,
  Vault,
  Events,
  // Filesystem types
  TAbstractFile,
  TFile,
  TFolder,
  FileSystemAdapter,
  // Settings UI
  Setting,
  SettingTab,
  PluginSettingTab: SettingTab,
  TextComponent,
  TextAreaComponent,
  ToggleComponent,
  DropdownComponent,
  ButtonComponent,
  SliderComponent,
  ColorComponent,
  // Views
  MarkdownView: class MarkdownView { getViewType() { return 'markdown'; } },
  ItemView: class ItemView { getViewType() { return 'empty'; } },
  // Modals
  Modal,
  FuzzySuggestModal,
  SuggestModal,
  Menu,
  // Markdown
  MarkdownRenderer,
  MarkdownPreviewRenderer,
  getFrontMatterInfo,
  parseFrontMatterEntries,
  parseFrontMatterAliases,
  htmlToMarkdown: (html) => html,
  // Search
  prepareFuzzySearch,
  sortSearchResults,
  // Keyboard
  Keymap,
  Scope,
  // Types
  Pos,
  Loc,
  // Misc
  Notice,
  WorkspaceLeaf: class WorkspaceLeaf {},
  // Utility
  normalizePath,
  requestUrl,
  request,
  debounce,
  addIcon,
  getIcon,
  setIcon,
  Platform: {
    isDesktop: true,
    isMobile: false,
    isMacOS: typeof navigator !== 'undefined' && /Mac/i.test(navigator.platform || ''),
    isWin: typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || ''),
    isLinux: typeof navigator !== 'undefined' && /Linux/i.test(navigator.platform || ''),
  },
};

// Attach to window so the loader can inject it without a module system.
window.__obsidian = obsidian;

// Also attach as a globally-accessible module map the loader uses.
window.__obsidianModule = obsidian;
