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

// Re-export Component and Plugin from Jasper's own base classes.
// plugins.js attaches them to the global scope at script-load time.
const Component = window.Component;
const Plugin = window.Plugin;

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
  async create(path, data, options) {
    await invokeApi('create_note', { rel: path, content: data, mtime_ms: options?.mtime });
    return new TFile(this, path);
  }
  async createBinary(path, data, options) {
    await invokeApi('create_attachment', { rel: path, bytes: Array.from(new Uint8Array(data)), mtime_ms: options?.mtime });
    return new TFile(this, path);
  }
  async createFolder(path) {
    await invokeApi('create_folder', { rel: path });
    const dir = path.endsWith('/') ? path : path + '/';
    return new TFolder(this, dir);
  }
  async read(file) {
    return await invokeApi('read_file', { rel: file.path });
  }
  async readBinary(file) {
    const bytes = await invokeApi('read_binary', { rel: file.path });
    return new Uint8Array(bytes).buffer;
  }
  cachedRead(file) { return this.read(file); }
  async modify(file, data, options) {
    await invokeApi('write_file', { rel: file.path, content: data, mtime_ms: options?.mtime });
  }
  async modifyBinary(file, data, options) {
    const bytes = Array.from(new Uint8Array(data));
    await invokeApi('write_binary', { rel: file.path, bytes, mtime_ms: options?.mtime });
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
    const cmd = permanent ? 'delete_permanent' : 'delete_trash';
    await invokeApi(cmd, { rel: file.path, system: false });
  }
  async trash(file, system) {
    await invokeApi('delete_trash', { rel: file.path, system: !!system });
  }
  async rename(file, newPath) {
    await invokeApi('rename_file', { rel: file.path, new_rel: newPath });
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
    this.workspace = {
      leftRibbon: new WorkspaceRibbon('left'),
      rightRibbon: new WorkspaceRibbon('right'),
      // Minimal workspace methods plugins may call
      getActiveFile() {
        return null; // Plugins don't usually use this directly from onload
      },
      onLayoutReady(callback) {
        if (typeof callback === 'function') callback();
      },
    };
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
  // Collapse multiple slashes, remove trailing slash (unless root).
  let p = path.replace(/\/+/g, '/');
  if (p.length > 1 && p.endsWith('/')) p = p.slice(0, -1);
  return p;
}

// Simple HTTP request utility (returns { status, text, json }).
async function requestUrl(opts) {
  const resp = await fetch(opts.url, {
    method: opts.method || 'GET',
    headers: opts.headers || {},
    body: opts.body || undefined,
  });
  const text = await resp.text();
  let json;
  try { json = JSON.parse(text); } catch (_) { json = null; }
  return { status: resp.status, text, json };
}

async function request(opts) { return requestUrl(opts); }

// ── Helper ──────────────────────────────────────────────────────────────

function invokeApi(cmd, args) {
  if (typeof window.__TAURI__?.core?.invoke === 'function') {
    return window.__TAURI__.core.invoke(cmd, args);
  }
  return Promise.reject(new Error('Tauri invoke not available'));
}

// ── Exported module object ──────────────────────────────────────────────

// This is what `require('obsidian')` returns inside a plugin's main.js.
// Plugin authors: `const { Plugin, Notice, Setting } = require('obsidian');`
const obsidian = {
  // Base classes
  Component,
  Plugin,
  App,
  Vault,
  Events,
  // Filesystem types
  TAbstractFile,
  TFile,
  TFolder,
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
  // Misc
  Notice,
  WorkspaceLeaf: class WorkspaceLeaf {},
  // Utility
  normalizePath,
  requestUrl,
  request,
  // Re-export these for Obsidian API parity
  parseFrontMatterAliases: (frontmatter) => {
    const aliases = frontmatter?.aliases || frontmatter?.alias;
    if (!aliases) return [];
    if (Array.isArray(aliases)) return aliases;
    return String(aliases).split(',').map(s => s.trim());
  },
  htmlToMarkdown: (html) => html, // stub — real impl needs turndown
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
