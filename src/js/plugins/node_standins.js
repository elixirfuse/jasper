// Node module stand-ins for plugins that load a module at startup but only
// use it for one feature Jasper cannot offer (running programs, sockets,
// terminal prompts). A stand-in lets the module LOAD so the plugin's other
// features work; every capability call throws. Nothing is ever executed or
// connected. Pure-JS members with no OS access (net.isIP, a synchronous
// AsyncLocalStorage) work. User decision 2026-12-18 ("load-only stand-ins").
//
// Two tiers:
// - COMMON: harmless for every plugin (`process` = the frozen process global,
//   `string_decoder` on TextDecoder). The compat scanner allows them.
// - Per plugin: `_STANDIN_PLUGINS` names which refusing modules a plugin
//   gets. Others keep the clear "needs the Node.js module" load error, which
//   tells the user more than a plugin that loads and then fails on every use.
// Read by plugin_loader.js `_runPluginFactory` at require time; loads after
// node_polyfills.js (it reads window.__jasperNodePolyfills.process lazily).
(function () {
  'use strict';

  const _STANDIN_PLUGINS = new Map([
    ['templater-obsidian', new Set(['child_process'])],
    // Copilot's local-agent backends; its HTTP chat path needs none of them.
    ['copilot', new Set(['child_process', 'net', 'readline', 'async_hooks', 'electron'])],
  ]);

  function refuser(id, mod, name) {
    return function () {
      const err = new Error(`[plugins] ${id}: ${mod}.${name} is not supported in Jasper`);
      err.code = 'ERR_NOT_SUPPORTED';
      throw err;
    };
  }

  function refusingModule(id, mod, names) {
    return Object.fromEntries(names.map(n => [n, refuser(id, mod, n)]));
  }

  function refusingClass(id, mod, name) {
    const refuse = refuser(id, mod, name);
    return class { constructor() { refuse(); } };
  }

  const IPV4 = /^(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(\.(25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}$/;
  function isIPv4(s) { return typeof s === 'string' && IPV4.test(s); }
  function isIPv6(s) {
    if (typeof s !== 'string' || !s.includes(':')) return false;
    try { new URL(`http://[${s}]/`); return true; } catch (_) { return false; }
  }

  // Synchronous approximation: the store is visible inside run() and to code
  // it calls synchronously, not across awaits. Enough for libraries that
  // create one at load and read it on a path Jasper never reaches.
  class AsyncLocalStorage {
    constructor() { this._store = undefined; this._active = false; }
    getStore() { return this._active ? this._store : undefined; }
    run(store, fn, ...args) {
      const prev = [this._store, this._active];
      this._store = store; this._active = true;
      try { return fn(...args); } finally { [this._store, this._active] = prev; }
    }
    exit(fn, ...args) {
      const prev = [this._store, this._active];
      this._active = false;
      try { return fn(...args); } finally { [this._store, this._active] = prev; }
    }
    enterWith(store) { this._store = store; this._active = true; }
    disable() { this._store = undefined; this._active = false; }
    static bind(fn) { return fn; }
    static snapshot() { return (fn, ...args) => fn(...args); }
  }

  class AsyncResource {
    constructor(type) { this.type = type; }
    runInAsyncScope(fn, thisArg, ...args) { return fn.apply(thisArg, args); }
    bind(fn) { return fn.bind(this); }
    emitDestroy() { return this; }
    asyncId() { return 0; }
    triggerAsyncId() { return 0; }
    static bind(fn) { return fn; }
  }

  function buildStandin(id, mod) {
    if (mod === 'child_process') {
      return refusingModule(id, mod,
        ['exec', 'execSync', 'execFile', 'execFileSync', 'spawn', 'spawnSync', 'fork']);
    }
    if (mod === 'net') {
      return {
        ...refusingModule(id, mod, ['createConnection', 'connect', 'createServer']),
        Socket: refusingClass(id, mod, 'Socket'),
        Server: refusingClass(id, mod, 'Server'),
        isIP: s => (isIPv4(s) ? 4 : (isIPv6(s) ? 6 : 0)),
        isIPv4,
        isIPv6,
      };
    }
    if (mod === 'readline') {
      return {
        ...refusingModule(id, mod, ['createInterface', 'emitKeypressEvents']),
        Interface: refusingClass(id, mod, 'Interface'),
      };
    }
    if (mod === 'electron') {
      // Inert: Copilot asks `ipcRenderer.sendSync('cli')` whether Obsidian's
      // CLI is enabled. Every sync message gets no answer (undefined, read as
      // "off"); nothing is sent anywhere. No shell, remote or webFrame.
      const noop = () => {};
      return {
        ipcRenderer: Object.freeze({
          sendSync: () => undefined,
          send: noop, on: noop, once: noop, off: noop,
          removeListener: noop, removeAllListeners: noop,
          invoke: async () => refuser(id, mod, 'ipcRenderer.invoke')(),
        }),
      };
    }
    if (mod === 'async_hooks') {
      return {
        AsyncLocalStorage,
        AsyncResource,
        executionAsyncId: () => 0,
        triggerAsyncId: () => 0,
        executionAsyncResource: () => ({}),
        createHook: () => ({ enable() { return this; }, disable() { return this; } }),
      };
    }
    return null;
  }

  class StringDecoder {
    constructor(encoding) {
      const enc = String(encoding || 'utf8').toLowerCase().replace('-', '');
      if (enc !== 'utf8') {
        const err = new Error(`[plugins] string_decoder: encoding ${encoding} is not supported in Jasper`);
        err.code = 'ERR_NOT_SUPPORTED';
        throw err;
      }
      this.encoding = 'utf8';
      this._d = new TextDecoder('utf-8');
    }
    write(buf) { return this._d.decode(buf, { stream: true }); }
    end(buf) {
      const head = buf ? this._d.decode(buf, { stream: true }) : '';
      return head + this._d.decode();
    }
  }

  const _common = {
    process: () => window.__jasperNodePolyfills?.process || null,
    string_decoder: () => Object.freeze({ StringDecoder }),
  };

  // Per-plugin globals the page lacks. SharedArrayBuffer needs cross-origin
  // isolation, which Jasper does not enable; Copilot only allocates one at
  // load for Atomics.wait sleeps in Windows file-retry loops. A plain
  // ArrayBuffer lets it load (Atomics.wait then throws if that path ever
  // runs). Not given to everyone: wasm code tests `typeof SharedArrayBuffer`
  // to pick a threaded build it could not run.
  // Smart Connections builds its embedding worker from a string that imports
  // Transformers.js from a CDN, which the CSP refuses. Its `Blob` puts the
  // bundled library there (local_embeddings.mjs). No WebGPU: the plugin would
  // pick a 69 MB model and a second engine for it, and only the CPU ones ship.
  const _CDN_TRANSFORMERS = 'https://cdn.jsdelivr.net/npm/@huggingface/transformers@4.2.0';
  class EmbeddingBlob extends Blob {
    constructor(parts = [], options) {
      super(Array.from(parts, part => (typeof part === 'string' && part.includes(_CDN_TRANSFORMERS)
        ? "Object.defineProperty(navigator, 'gpu', { value: undefined });"
          + part.replaceAll(_CDN_TRANSFORMERS, new URL('js/plugins/local_embeddings.mjs', document.baseURI).href)
        : part)), options);
    }
  }
  const _PLUGIN_GLOBALS = new Map([
    ['smart-connections', { Blob: EmbeddingBlob }],
    ['copilot', { SharedArrayBuffer: ArrayBuffer }],
    // Unset, Git starts a local server for its password prompt. Jasper refuses
    // listening servers, and Git then never becomes ready. git takes an empty
    // value as "no prompt program": it uses the credential helper or the SSH
    // agent, and fails with a message when neither knows the password.
    ['obsidian-git', {
      get process() {
        const base = window.__jasperNodePolyfills.process;
        return Object.freeze({ ...base, env: Object.freeze({ ...base.env, SSH_ASKPASS: '' }) });
      },
    }],
  ]);
  window.__jasperPluginGlobal = function (id, name) {
    if (name === 'SharedArrayBuffer' && typeof SharedArrayBuffer === 'function') {
      return SharedArrayBuffer;
    }
    const g = _PLUGIN_GLOBALS.get(id);
    return g && Object.prototype.hasOwnProperty.call(g, name) ? g[name] : undefined;
  };

  // Settings that cannot work in Jasper, handed to the plugin as off. Git finds
  // the user's shell with os.userInfo() and runs it to import its variables.
  // Jasper gives it neither, so it always ended with the inherited environment
  // anyway, after an error at every launch.
  const _PLUGIN_FIXED_SETTINGS = new Map([['obsidian-git', { importShellEnvironment: false }]]);
  window.__jasperPluginSettings = function (id, data) {
    const fixed = _PLUGIN_FIXED_SETTINGS.get(id);
    return fixed ? { ...data, ...fixed } : data;
  };

  // Libraries a named plugin would otherwise import from a CDN, which the CSP
  // refuses: remote code would run unreviewed. Smart Connections draws its
  // graph with `window.d3` when there is one and imports d3 from jsdelivr when
  // not. Loaded with the plugin, because it looks synchronously.
  const _PLUGIN_LIBRARIES = new Map([['smart-connections', { global: 'd3', src: 'vendor/d3.min.js' }]]);
  const _libraryLoads = new Map();
  window.__jasperPluginLibrary = function (id) {
    const lib = _PLUGIN_LIBRARIES.get(id);
    if (!lib || window[lib.global]) return Promise.resolve();
    if (!_libraryLoads.has(lib.src)) {
      _libraryLoads.set(lib.src, new Promise(resolve => {
        const script = document.createElement('script');
        script.src = lib.src;
        script.onload = script.onerror = () => {
          // Without it only that feature is missing, so the plugin still loads.
          if (!window[lib.global]) {
            console.warn(`[plugins] ${id}: ${lib.src} did not load`);
            _libraryLoads.delete(lib.src);
          }
          resolve();
        };
        document.head.appendChild(script);
      }));
    }
    return _libraryLoads.get(lib.src);
  };

  // A lasting window.require for named plugins whose code reads it after
  // load (Copilot's CLI check; user decision 2026-12-18). The plugin gets its
  // own `window` as a parameter of its IIFE: the real window, plus `require`.
  // The page's window is not touched, so no other script can see it. (A
  // getter keyed on the caller's stack does not work: WebKit leaves the
  // sourceURL of evaluated code out of Error.stack.)
  const _OWN_WINDOW_PLUGINS = new Set(['copilot']);
  window.__jasperPluginWindow = function (id, req) {
    if (!_OWN_WINDOW_PLUGINS.has(id) || typeof req !== 'function') return window;
    const bound = new WeakMap();
    const proxy = new Proxy(window, {
      get(target, key) {
        if (key === 'require') return req;
        if (key === 'window') return proxy; // `x.window === x` is React's window test
        const v = Reflect.get(target, key, target);
        // Native methods (no `prototype`) throw when `this` is not the real
        // window. Constructors and page functions pass through unchanged.
        if (typeof v !== 'function' || 'prototype' in v) return v;
        if (!bound.has(v)) bound.set(v, v.bind(target));
        return bound.get(v);
      },
      set: (target, key, value) => Reflect.set(target, key, value, target),
      has: (target, key) => key === 'require' || Reflect.has(target, key),
    });
    return proxy;
  };

  function _errNotSupported(label) {
    const err = new Error(label);
    err.code = 'ERR_NOT_SUPPORTED';
    return err;
  }

  function _validateHttpUrl(url) {
    if (typeof url !== 'string' || !url.trim()) {
      throw _errNotSupported('electron.shell.openExternal requires an http:// or https:// URL');
    }
    let parsed;
    try { parsed = new URL(url); } catch (_) {
      throw _errNotSupported(`electron.shell.openExternal: invalid URL`);
    }
    if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
      throw _errNotSupported(`electron.shell.openExternal: scheme ${parsed.protocol} is not permitted in Jasper`);
    }
    return parsed.href;
  }

  // Narrow safe `electron` subset available to plugins (Phase 1.4):
  // - shell.openExternal: http(s) only, routed through Rust nav_policy via webviewer_open_external
  // - clipboard.readText / writeText: standard Web Clipboard API
  // - ipcRenderer: inert no-op for copilot (CLI check), throwing for others
  // - remote, webFrame, app, dialog: intentionally absent (undefined)
  window.__jasperSafeElectron = function (id) {
    const noop = () => {};
    const shell = Object.freeze({
      openExternal: async (url) => {
        const href = _validateHttpUrl(url);
        if (window.__TAURI__?.core?.invoke) {
          return window.__TAURI__.core.invoke('webviewer_open_external', { url: href });
        }
        throw _errNotSupported('electron.shell.openExternal is unavailable outside Tauri');
      },
      openPath: async () => { throw _errNotSupported(`[plugins] ${id}: electron.shell.openPath is not supported in Jasper`); },
      showItemInFolder: () => { throw _errNotSupported(`[plugins] ${id}: electron.shell.showItemInFolder is not supported in Jasper`); },
      trashItem: async () => { throw _errNotSupported(`[plugins] ${id}: electron.shell.trashItem is not supported in Jasper`); },
      beep: () => { throw _errNotSupported(`[plugins] ${id}: electron.shell.beep is not supported in Jasper`); },
    });
    const clipboard = Object.freeze({
      readText: async () => {
        if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.readText === 'function') {
          return navigator.clipboard.readText();
        }
        throw _errNotSupported('electron.clipboard.readText is unavailable');
      },
      writeText: async (text) => {
        if (typeof navigator !== 'undefined' && navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
          return navigator.clipboard.writeText(String(text ?? ''));
        }
        throw _errNotSupported('electron.clipboard.writeText is unavailable');
      },
    });
    const ipcRenderer = id === 'copilot'
      ? Object.freeze({
          sendSync: () => undefined,
          send: noop, on: noop, once: noop, off: noop,
          removeListener: noop, removeAllListeners: noop,
          invoke: async () => refuser(id, 'electron', 'ipcRenderer.invoke')(),
        })
      : Object.freeze({
          sendSync: refuser(id, 'electron', 'ipcRenderer.sendSync'),
          send: refuser(id, 'electron', 'ipcRenderer.send'),
          on: refuser(id, 'electron', 'ipcRenderer.on'),
          once: refuser(id, 'electron', 'ipcRenderer.once'),
          off: refuser(id, 'electron', 'ipcRenderer.off'),
          removeListener: refuser(id, 'electron', 'ipcRenderer.removeListener'),
          removeAllListeners: refuser(id, 'electron', 'ipcRenderer.removeAllListeners'),
          invoke: async () => refuser(id, 'electron', 'ipcRenderer.invoke')(),
        });
    return Object.freeze({ shell, clipboard, ipcRenderer });
  };

  // Returns the module for `bare` (no `node:` prefix), or null to let the
  // loader refuse it.
  window.__jasperNodeStandin = function (id, bare) {
    if (Object.prototype.hasOwnProperty.call(_common, bare)) return _common[bare]();
    if (bare === 'electron') return window.__jasperSafeElectron(id);
    const allowed = _STANDIN_PLUGINS.get(id);
    if (!allowed || !allowed.has(bare)) return null;
    return Object.freeze(buildStandin(id, bare));
  };
})();
