/* ═══════════════════════════════════════════════════════
   JASPER UI — plugin_loader.js
   Plugin loader: runs a plugin's approved main.js in a controlled
   context where `require('obsidian')` returns the Obsidian API shim
   (obsidian.js), instantiates the Plugin subclass, calls onload(), and
   manages teardown on vault close.

   Security model (consent gate, 2026-07-10):
   - Core plugins are native app features, never JS loaded from the vault, so
     nothing discovered under .jasper/plugins/ bypasses the gate below.
   - Community plugins (user-installed under .jasper/plugins/) require
     PER-DEVICE trust recorded in the global app config (jasper.json's
     approved_plugins map, keyed by vault id → trusted plugin ids). The
     synced .jasper/community-plugins.json enable-state alone does NOT
     trigger a load: _bootPlugins (main.js) checks is_plugin_trusted
     before evaluating a community plugin's main.js. A plugin not yet
     trusted is skipped with a notice pointing to Settings → Community
     Plugins to review and trust it. This closes the synced-vault RCE
     path where a writable synced folder could plant + enable a plugin.
   - main.js never reaches this file as text. prepare_trusted_plugin verifies
     it and the manifest against the pin (code hash, runtime and declared
     permissions) and returns a one-use script URL for exactly those bytes, so
     a sync client swapping either file cannot win the race.
   - Plugin network access (requestUrl) is governed by CSP connect-src
     in tauri.conf.json — see obsidian.js's requestUrl doc comment.
   - The code runs in the webview origin (tauri://localhost)
     which already has full IPC access — plugin code runs at the same
     privilege level as Jasper's own frontend code. This is the same
     trust model as Obsidian Desktop.
   - CSP: this loader needs no 'unsafe-eval'. Approved code is a <script> from
     jasper-plugin: (commands/plugin_script.rs), a scheme that serves nothing
     else. The page still carries 'unsafe-eval' (tauri.conf.json) for plugins
     that generate code themselves, such as Templater and dataviewjs. Never
     add eval, new Function or a string timer here.
   - Plugin CSS (styles.css) is injected as a <style> tag scoped to
     the plugin's id so it can be removed on unload.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Plugin registry ─────────────────────────────────────────────────────

// Map of plugin id -> live Plugin instance, populated by loadPlugins().
// Used by the unload path to reverse teardown in reverse load order.
const _loadedPlugins = new Map();

// Track which plugin ids are currently loading (to prevent double-load
// from concurrent calls): id -> the in-flight load's promise.
const _loadingPlugins = new Map();

// Bumped by unloadAllPlugins. A load still awaiting (main.js read, loadCSS,
// an async onload) when everything is unloaded, as on a vault switch, was not
// in _loadedPlugins yet, so the unload missed it and it came up afterwards,
// running against the next vault. Each load and each loadPlugins loop
// carries the generation it started in and stops once it moves on.
let _pluginLoadGen = 0;

// Why each plugin that was enabled and trusted did not come up, kept until the
// next unloadAllPlugins so Settings → Community plugins can show it:
// id -> { stage: 'eval' | 'onload' | 'export', module?: string, message }.
// Before this a failed plugin only logged to the console and its row still
// looked enabled and healthy.
const _pluginLoadErrors = new Map();

// Absolute install folder per plugin id, from list_plugins. Plugins see the
// vault-relative `manifest.dir` (`.jasper/plugins/<id>`, Obsidian's
// `<configDir>/plugins/<id>`) and join it into `vault.adapter` paths; the
// adapter refuses absolute paths, so handing them this one broke every plugin
// that keeps files next to its data.json (QuickAdd, Copilot, Iconize...).
// Jasper's own Plugin.loadCSS/loadData/saveData read this map instead, since
// the Rust plugin-file commands validate an absolute folder.
const _pluginAbsDirs = new Map();

function _vaultRelativePluginDir(app, id) {
  const configDir = (typeof app?.vault?.configDir === 'string' && app.vault.configDir) || '.jasper';
  return `${configDir}/plugins/${id}`;
}

// Thrown by the plugin `require` for a module Jasper does not provide; the
// `module` field lets the UI say which one, in the user's language.
const UNSUPPORTED_MODULE = 'JASPER_UNSUPPORTED_MODULE';
function _unsupportedModuleError(id, name) {
  const err = new Error(`[plugins] ${id}: require('${name}') is not supported`);
  err.code = UNSUPPORTED_MODULE;
  err.module = String(name);
  return err;
}

// First line of whatever a plugin threw. Plugins also reject with plain
// objects (Iconize: an IPC error `{ code, message }`), so not only Errors.
function _firstErrorLine(err) {
  let text;
  if (err instanceof Error) text = err.message ? `${err.name}: ${err.message}` : err.name;
  else if (err && typeof err === 'object' && typeof err.message === 'string') text = err.message;
  else if (err && typeof err === 'object') {
    try { text = JSON.stringify(err); } catch (_) { text = String(err); }
  } else text = String(err);
  const line = String(text).split('\n').map(l => l.trim()).find(Boolean) || '';
  return line.length > 300 ? line.slice(0, 299) + '…' : line;
}

function _recordLoadError(id, stage, err, name) {
  const entry = { stage, name, message: _firstErrorLine(err) };
  if (err && err.code === UNSUPPORTED_MODULE && typeof err.module === 'string') entry.module = err.module;
  _pluginLoadErrors.set(id, entry);
}

// ── Public API ──────────────────────────────────────────────────────────

// Load every plugin whose id is in `enabledIds` (from core or community
// enable-state). Plugins are loaded in order — each onload() is awaited
// before the next starts. After all plugins load, the "plugin-load"
// event is emitted on the App so the UI can show ribbon icons.
//
// `pluginDirs`: array of { id, dir } from list_plugins (the manifest scan),
// filtered to only those whose id appears in enabledIds.
let _pluginVendorPromise = null;

function _injectVendorScript(src) {
  return new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = src;
    script.async = true;
    script.onload = () => resolve();
    script.onerror = () => reject(new Error(`${src} failed to load`));
    document.head.appendChild(script);
  });
}

function _ensurePluginVendorBundles() {
  const needMoment = typeof window.moment !== 'function';
  const needYaml = !(window.JasperYaml && typeof window.JasperYaml.load === 'function');
  const needLucideFull = window.__jasperLucideFull !== true;
  if (!needMoment && !needYaml && !needLucideFull) return Promise.resolve();
  if (_pluginVendorPromise) return _pluginVendorPromise;
  const isTest = window.location.pathname.includes('/tests/');
  const prefix = isTest ? '../vendor/' : 'vendor/';
  const tasks = [];
  if (needMoment) tasks.push(_injectVendorScript(`${prefix}moment.min.js`));
  if (needYaml) tasks.push(_injectVendorScript(`${prefix}js-yaml.bundle.js`));
  if (needLucideFull) tasks.push(_injectVendorScript(`${prefix}lucide-icons.bundle.js`));
  _pluginVendorPromise = Promise.all(tasks).catch((err) => {
    _pluginVendorPromise = null;
    throw err;
  });
  return _pluginVendorPromise;
}

async function loadPlugins(pluginDirs, app) {
  if (pluginDirs && pluginDirs.length > 0) {
    await _ensurePluginVendorBundles();
  }
  // Sort by id for deterministic load order.
  const sorted = [...pluginDirs].sort((a, b) => a.id.localeCompare(b.id));

  const gen = _pluginLoadGen;
  const failedBefore = new Set(_pluginLoadErrors.keys());
  for (const { id, dir } of sorted) {
    if (gen !== _pluginLoadGen) return; // everything was unloaded meanwhile
    // An earlier load of this id may still be finishing (or cancelling
    // itself after an unload): wait for it rather than skip the plugin.
    if (_loadingPlugins.has(id)) await _loadingPlugins.get(id);
    if (gen !== _pluginLoadGen) return;
    if (_loadedPlugins.has(id)) continue;
    await _loadOnePlugin(id, dir, app);
  }
  if (gen !== _pluginLoadGen) return;

  // One notice per run for plugins that newly failed (Obsidian shows one per
  // plugin); the reason is in Settings → Community plugins.
  const failed = sorted.map(p => p.id).filter(id => _pluginLoadErrors.has(id) && !failedBefore.has(id));
  if (failed.length && typeof showToast === 'function' && typeof I18n !== 'undefined') {
    const names = failed.map(id => _pluginLoadErrors.get(id).name || id).join(', ');
    showToast(I18n.t('notice.plugins_failed_to_load', { names }));
  }

  // Emit plugin-load event and flush queued onLayoutReady callbacks.
  if (typeof app?.workspace?.onLayoutReady === 'function') {
    app.workspace.onLayoutReady(() => {
      app.vault.trigger('plugin-load');
    });
    app.workspace._flushLayoutReady?.();
  }
}

// Unload every loaded plugin in reverse order (matching Obsidian:
// last-in-first-out). Calls onunload(), then the Component unload chain
// (children, events, intervals). Clears CSS injection.
async function unloadAllPlugins(app) {
  _pluginLoadGen++; // cancels loads still in flight (see _pluginLoadGen)
  _pluginLoadErrors.clear();
  const ids = [..._loadedPlugins.keys()].reverse();
  // Each call unloads its plugin before it first waits, so the order holds.
  // What is waited for is worker plugins finishing, all of them at once.
  await Promise.all(ids.map((id) => _unloadOnePlugin(id)));
  app?._teardownPluginRegistrations?.();
}

// Reload all plugins: unload everything, then reload only those in
// enabledIds. Used when the user changes enable-state in Settings.
async function reloadPlugins(pluginDirs, app) {
  await unloadAllPlugins(app);
  await loadPlugins(pluginDirs, app);
}

// ── Single-plugin load/unload ───────────────────────────────────────────

function _loadOnePlugin(id, dir, app) {
  const p = _loadOnePluginInner(id, dir, app, _pluginLoadGen);
  _loadingPlugins.set(id, p);
  const done = () => { if (_loadingPlugins.get(id) === p) _loadingPlugins.delete(id); };
  p.then(done, done);
  return p;
}

// Tear down a load that was cancelled part-way. Component.unload() returns
// early unless _loaded is set, which is false before load() and again after an
// unload that ran while onload was still awaiting; what was registered since
// (the CSS <style>, late onload registrations) would stay live.
function _teardownCancelledLoad(id, instance) {
  if (_loadedPlugins.get(id) === instance) _loadedPlugins.delete(id);
  instance._loaded = true;
  try { instance.unload(); } catch (err) { console.error(`[plugins] ${id}: unload after cancelled load threw`, err); }
  window.__jasperNodeHttpAbortPlugin?.(id);
}

async function _loadOnePluginInner(id, dir, app, gen) {
  const cancelled = () => gen !== _pluginLoadGen;
  _pluginLoadErrors.delete(id);
  let stage = 'eval';
  let pluginName = '';
  try {
    // 1. Have main.js and the manifest verified against the pin in one read.
    //    The manifest decides below whether the code runs isolated, so it
    //    must never come from read_plugin_file, which checks nothing.
    const prepared = await _prepareTrustedPlugin(id);
    if (cancelled()) return;
    const { url, code, manifest } = prepared || {};
    if (!manifest || !(url || code)) {
      console.warn(`[plugins] ${id}: missing, unreadable, changed, or not trusted; skipping`);
      return;
    }
    if (typeof manifest?.name === 'string') pluginName = manifest.name;

    // minAppVersion targets Obsidian's version; Jasper emulates apiVersion.
    // Warn rather than skip: most plugins run fine one minor version ahead.
    const minApp = manifest?.minAppVersion;
    const reqVer = window.__obsidianModule?.requireApiVersion;
    if (minApp && typeof reqVer === 'function' && !reqVer(String(minApp))) {
      console.warn(`[plugins] ${id}: requires API ${minApp}, Jasper emulates ${window.__obsidianModule.apiVersion}; it may not work`);
    }

    // Obsidian's DOM prototype helpers (empty/createEl/...) are installed on
    // the first real plugin load only, so plugin-free vaults never touch the
    // shared prototypes (obsidian/dom.js).
    window._installObsidianDomHelpers?.();
    window.app = app;
    // app.secretStorage is synchronous: read this vault's plugin secrets
    // before the first plugin runs (once per vault; see obsidian/app.js).
    await app?.secretStorage?._ensureLoaded?.();
    if (cancelled()) return;

    // 2. Isolated Web Worker runtime for Jasper-native plugins declaring
    //    `manifest.jasper.runtime === "worker"`. No window, document, or __TAURI__.
    if (manifest?.jasper?.runtime === 'worker') {
      // Approval for an isolated worker never permits running in the page.
      if (typeof window.__jasperLaunchWorkerPlugin !== 'function') {
        throw new Error('The isolated plugin runtime is unavailable.');
      }
      stage = 'onload';
      _pluginAbsDirs.set(id, dir);
      const workerManifest = { ...manifest, id, dir: _vaultRelativePluginDir(app, id) };
      const host = await window.__jasperLaunchWorkerPlugin(id, code, workerManifest, app);
      if (cancelled()) { host.unload(); return; }
      _loadedPlugins.set(id, host);
      console.log(`[plugins] loaded (worker): ${id} (${manifest?.name || id})`);
      return;
    }

    // 3. Run the plugin code. The code should export a Plugin
    //    subclass via module.exports (CommonJS) or a default export.
    await window.__jasperPluginLibrary?.(id);
    const factory = await _loadPluginFactory(url);
    if (cancelled()) return;
    const PluginClass = _runPluginFactory(factory, id, dir, app);

    if (!PluginClass || typeof PluginClass !== 'function') {
      console.warn(`[plugins] ${id}: main.js did not export a Plugin class, got ${typeof PluginClass}`);
      _pluginLoadErrors.set(id, { stage: 'export', message: '', name: pluginName });
      return;
    }
    stage = 'onload';

    // 4. Instantiate. On success, CSS is injected by Plugin.loadCSS()
    //    which registers style removal so the unload chain handles cleanup.
    _pluginAbsDirs.set(id, dir);
    const instance = new PluginClass(app, {
      ...manifest,
      id,
      dir: _vaultRelativePluginDir(app, id),
    });

    // 5. Load CSS (inside Plugin.register() so it auto-removes on unload).
    await instance.loadCSS();
    if (cancelled()) { _teardownCancelledLoad(id, instance); return; }

    _loadedPlugins.set(id, instance);

    try {
      // Plugin.load() is async — it awaits onload(), then loads children.
      await instance.load();
      if (cancelled()) { _teardownCancelledLoad(id, instance); return; }
      console.log(`[plugins] loaded: ${id} (${manifest?.name || id})`);
      app?.plugins?.trigger?.('changed');
    } catch (err) {
      console.error(`[plugins] ${id}: onload() threw`, err);
      // Roll back injected CSS and partial registrations so failed plugins don't leak.
      _loadedPlugins.delete(id);
      try { instance.unload(); } catch (_) {}
      window.__jasperNodeHttpAbortPlugin?.(id);
      if (!cancelled()) _recordLoadError(id, 'onload', err, pluginName);
    }
  } catch (err) {
    console.error(`[plugins] ${id}: failed to load`, err);
    if (!cancelled()) _recordLoadError(id, stage, err, pluginName);
  }
}

async function _unloadOnePlugin(id) {
  const instance = _loadedPlugins.get(id);
  if (!instance) return;
  _loadedPlugins.delete(id);

  // Plugin.unload() handles CSS removal via its register() chain
  // (loadCSS registers the style-removal teardown).
  let unloading;
  try {
    unloading = instance.unload();
  } catch (err) {
    console.error(`[plugins] ${id}: onunload() threw`, err);
  }
  window.__jasperNodeHttpAbortPlugin?.(id);
  if (window.__TAURI__?.core?.invoke) {
    window.__TAURI__.core.invoke('plugin_exec_stop_plugin', { pluginId: id }).catch(() => {});
  }
  // Bounded by worker_host.js. Never wait on what an ordinary plugin returns.
  if (instance._isWorkerHost) await unloading;

  console.log(`[plugins] unloaded: ${id}`);
  window.__pluginApp?.plugins?.trigger?.('changed');
}

// ── Running plugin code ─────────────────────────────────────────────────

// What a plugin's code receives, by name. Rust writes the function around the
// code (WRAPPER_PARAMS in commands/plugin_script.rs); a Rust test keeps the two
// lists equal. `Blob` comes separately, from an outer function, so a bundle
// may still declare its own.
const _PLUGIN_WRAPPER_PARAMS = 'module,exports,require,console,setTimeout,setInterval,clearTimeout,clearInterval,Promise,Array,Object,String,Number,Boolean,RegExp,Error,Date,JSON,Math,parseInt,parseFloat,isNaN,isFinite,Buffer,process,global,SharedArrayBuffer,window,undefined'.split(',');

// Loads the script prepare_trusted_plugin made ready. It leaves the wrapped
// code as a function on its own element; nothing of the plugin has run yet.
// A syntax error is only reported to the window, so it is picked up there and
// thrown, for the message in Settings. Without `crossOrigin` the browser would
// replace that message with "Script error.".
function _loadPluginFactory(url) {
  return new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.crossOrigin = 'anonymous';
    script.src = url;
    let syntaxError = null;
    // Fires right before this script's `load`, so with two plugins loading at
    // once the last one seen is still this script's own.
    const onError = (ev) => {
      if (!(ev.error instanceof SyntaxError)) return;
      syntaxError = ev.error;
      ev.preventDefault();
    };
    window.addEventListener('error', onError);
    const finish = (settle, value) => {
      window.removeEventListener('error', onError);
      script.remove();
      settle(value);
    };
    script.onload = () => {
      const factory = script.__jasperFactory;
      if (typeof factory === 'function') finish(resolve, factory);
      else finish(reject, syntaxError || new SyntaxError('the plugin code could not be parsed'));
    };
    script.onerror = () => finish(reject, new Error('the plugin code was refused'));
    document.head.appendChild(script);
  });
}

// Runs a plugin's code and returns the exported class. The code has the
// webview origin's privileges: no sandboxing beyond what that origin has.
//
// It is a function that receives, among others:
//   module  — CommonJS module object (plugin sets module.exports)
//   exports — alias for module.exports
//   require — function that, when called as require('obsidian'), returns
//             the Obsidian API shim (window.__obsidianModuleFor(id)).
const _warnedDeprecatedCm6 = new Set();

function _runPluginFactory(factory, id, pluginDir, app) {
  const module = { exports: {} };
  const exports = module.exports;
  const poly = window.__jasperNodePolyfills || {};
  const liveApp = app || window.__pluginApp || null;
  let obsidianModule = null;

  const require = function (name) {
    if (name === 'obsidian') {
      return (obsidianModule ||= window.__obsidianModuleFor?.(id) ?? window.__obsidianModule);
    }
    const realModules = window.JasperEditor?.modules;
    if (realModules && Object.prototype.hasOwnProperty.call(realModules, name)) {
      return realModules[name];
    }
    const realAliases = window.JasperEditor?.deprecatedAliases;
    if (realAliases && Object.prototype.hasOwnProperty.call(realAliases, name)) {
      if (!_warnedDeprecatedCm6.has(name)) {
        _warnedDeprecatedCm6.add(name);
        console.warn(`[plugins] ${id}: '${name}' is a deprecated CodeMirror 6 alias; import from the active @codemirror/* packages instead`);
      }
      return realAliases[name];
    }
    const bare = typeof name === 'string' && name.startsWith('node:') ? name.slice(5) : name;
    if (bare === 'jasper') {
      if (typeof window.__jasperApiFor === 'function') {
        return window.__jasperApiFor(id, liveApp, null);
      }
    }
    if (bare === 'stream' && window.__jasperNodeStream) {
      return window.__jasperNodeStream;
    }
    if (bare === 'zlib' && window.__jasperNodeZlib) {
      return window.__jasperNodeZlib;
    }
    if ((bare === 'http' || bare === 'https') && typeof window.__jasperNodeHttpFor === 'function') {
      return window.__jasperNodeHttpFor(id, `${bare}:`);
    }
    if (bare === 'child_process' && typeof window.__jasperNodeChildProcessFor === 'function') {
      return window.__jasperNodeChildProcessFor(id);
    }
    if (bare === 'fs/promises') {
      if (typeof window._createVaultFsShim === 'function' && liveApp) {
        return (liveApp._vaultFsShim ||= window._createVaultFsShim(liveApp)).promises;
      }
    }
    if (bare === 'fs') {
      if (typeof window._createVaultFsShim === 'function' && liveApp) {
        return (liveApp._vaultFsShim ||= window._createVaultFsShim(liveApp));
      }
    }
    if (Object.prototype.hasOwnProperty.call(poly, bare) && bare !== 'Buffer' && bare !== 'process') {
      return poly[bare];
    }
    // Load-only stand-ins (node_standins.js): `process`/`string_decoder` for
    // every plugin, refusing modules only for the plugins it names.
    const standin = typeof window.__jasperNodeStandin === 'function'
      ? window.__jasperNodeStandin(id, bare) : null;
    if (standin) return standin;
    // Headless fallback stubs when cm-editor.bundle.js is not loaded.
    if (name === '@codemirror/view') {
      return (window.CodeMirrorViewModule ||= {
        EditorView: class EditorView {
          constructor(config) { this.state = config.state; this.dom = document.createElement('div'); }
          destroy() {}
        },
        keymap: {},
        placeholder: () => [],
        drawSelection: () => [],
        highlightActiveLine: () => [],
        highlightSpecialChars: () => [],
        rectangularSelection: () => [],
        crosshairCursor: () => [],
        ViewPlugin: { define: () => ({}) },
        Decoration: { replace: () => ({}), mark: () => ({}), widget: () => ({}) },
        WidgetType: class WidgetType { constructor() {} toDOM() { return document.createElement('span'); } },
      });
    }
    if (name === '@codemirror/state') {
      return (window.CodeMirrorStateModule ||= {
        EditorState: { create: () => ({ doc: { toString: () => '' } }) },
        StateField: { define: () => ({}) },
        StateEffect: { define: () => ({}) },
        RangeSet: { of: () => ({}) },
        RangeSetBuilder: class RangeSetBuilder { add() {} finish() { return {}; } },
        Text: { of: (s) => ({ toString: () => s, length: s.length }) },
        EditorSelection: { cursor: () => ({}) },
        Transaction: {},
        Annotation: { define: () => ({}) },
      });
    }
    if (name === '@codemirror/language') {
      return (window.CodeMirrorLanguageModule ||= {
        syntaxTree: () => null,
        syntaxHighlighting: () => [],
        foldGutter: () => [],
        indentOnInput: () => [],
        bracketMatching: () => [],
        foldService: () => [],
        LanguageSupport: class LanguageSupport {},
        StreamLanguage: { define: () => ({}) },
      });
    }
    if (name === '@codemirror/commands') {
      return (window.CodeMirrorCommandsModule ||= {
        history: () => [],
        historyKeymap: [],
        indentMore: {},
        indentLess: {},
      });
    }
    // Lezer parser stubs (Obsidian ships these to plugins).
    if (name === '@lezer/common') {
      return (window.LezerCommonModule ||= {
        NodeType: { define: () => ({}) },
        NodeSet: class NodeSet {},
        Tree: class Tree {},
        TreeCursor: class TreeCursor {},
        Input: class Input {},
        parseMixed: () => ({}),
      });
    }
    if (name === '@lezer/lr') {
      return (window.LezerLrModule ||= {
        LRParser: class LRParser {},
        ContextTracker: class ContextTracker {},
      });
    }
    if (name === '@lezer/highlight') {
      return (window.LezerHighlightModule ||= {
        HighlightStyle: { define: () => ({}) },
        tags: {},
        classHighlightStyle: () => ({}),
      });
    }
    throw _unsupportedModuleError(id, name);
  };

  // Some bundles (Importer) call `window.require(...)` at top level, as
  // Electron's renderer has one. For the synchronous run only, that global
  // is this plugin's own restricted `require` (same module map, never an
  // unrestricted one); `finally` puts back whatever was there before, so a
  // throwing plugin cannot leave it installed and later code cannot reach it.
  //
  // `globalThis.process` follows the same rule, as the frozen process the
  // plugin already gets as a parameter: Copilot's bundle starts with
  // `var process = globalThis.process || {mobile stub}`, which replaces that
  // parameter, and its desktop path then reads `process.stdout`. A lasting
  // global would flip every script's "running in Node" check.
  // `global.Buffer` too: Git reads that, never the bare name, as it loads.
  const prevRequire = Object.getOwnPropertyDescriptor(window, 'require');
  const prevProcess = Object.getOwnPropertyDescriptor(window, 'process');
  const prevBuffer = Object.getOwnPropertyDescriptor(window, 'Buffer');
  const pluginProcess = window.__jasperPluginGlobal?.(id, 'process') || poly.process;
  try {
    Object.defineProperty(window, 'require', {
      value: require, writable: true, configurable: true, enumerable: false,
    });
    if (poly.Buffer) {
      Object.defineProperty(window, 'Buffer', {
        value: poly.Buffer, writable: true, configurable: true, enumerable: false,
      });
    }
    if (pluginProcess) {
      Object.defineProperty(window, 'process', {
        value: pluginProcess, writable: true, configurable: true, enumerable: false,
      });
    }
    const values = {
      module, exports, require,
      console, setTimeout, setInterval, clearTimeout, clearInterval,
      Promise, Array, Object, String, Number, Boolean, RegExp, Error,
      Date, JSON, Math, parseInt, parseFloat, isNaN, isFinite,
      Buffer: poly.Buffer, process: pluginProcess, global: window,
      // undefined (a ReferenceError becomes a TypeError) unless the page has
      // one or node_standins.js gives this plugin a stand-in.
      SharedArrayBuffer: window.__jasperPluginGlobal?.(id, 'SharedArrayBuffer'),
      // The page's window, except for a plugin node_standins.js names (Copilot).
      window: window.__jasperPluginWindow?.(id, require) || window,
    };
    // CommonJS semantics: top-level `this` is module.exports.
    const pluginBlob = window.__jasperPluginGlobal?.(id, 'Blob') || Blob;
    const result = factory(pluginBlob).apply(module.exports, _PLUGIN_WRAPPER_PARAMS.map((name) => values[name]));
    const exported = result || module.exports;
    return (exported && typeof exported === 'object' && typeof exported.default === 'function')
      ? exported.default
      : exported;
  } catch (err) {
    console.error(`[plugins] ${id}: its code threw while loading`, err);
    throw err;
  } finally {
    if (prevRequire) Object.defineProperty(window, 'require', prevRequire);
    else delete window.require;
    if (prevProcess) Object.defineProperty(window, 'process', prevProcess);
    else delete window.process;
    if (prevBuffer) Object.defineProperty(window, 'Buffer', prevBuffer);
    else delete window.Buffer;
  }
}

// ── File I/O ─────────────────────────────────────────────────────────────

// Reads a text file from the plugin directory via the Tauri backend.
// Returns the file contents as a string, or null if the file doesn't
// exist or can't be read.
async function _readPluginFile(dir, filename) {
  if (!window.__TAURI__?.core?.invoke) {
    // Headless / test mode: return null so the loader skips gracefully.
    return null;
  }
  try {
    return await window.__TAURI__.core.invoke('read_plugin_file', {
      dir,
      filename,
    });
  } catch (err) {
    // File doesn't exist or can't be read — not an error for optional
    // files like styles.css.
    return null;
  }
}

// Has Rust verify an approved plugin. Returns { manifest, url } for one that
// runs in the page, { manifest, code } for one that runs in a Worker, or null
// when untrusted, changed since trust, or outside Tauri.
async function _prepareTrustedPlugin(id) {
  if (!window.__TAURI__?.core?.invoke) return null;
  try {
    return await window.__TAURI__.core.invoke('prepare_trusted_plugin', { pluginId: id });
  } catch (err) {
    console.warn(`[plugins] ${id}: verified read refused:`, err);
    return null;
  }
}

// Wire the file reader into plugins.js so Plugin.loadCSS(), loadData(),
// and saveData() can use the Tauri-backed reader.
if (typeof window.__setPluginFileReader === 'function') {
  window.__setPluginFileReader(_readPluginFile);
}

// ── Plugin command hooks (wired into Command Palette) ─────────────────

window._pluginCommands = window._pluginCommands || new Map();

if (typeof window.registerCommand !== 'function') {
  window.registerCommand = function (cmd) {
    if (!cmd || !cmd.id || !cmd.name) return;
    window._pluginCommands.set(cmd.id, cmd);
  };
}

if (typeof window.unregisterCommand !== 'function') {
  window.unregisterCommand = function (id) {
    if (!id) return;
    window._pluginCommands.delete(id);
  };
}

// Register a plugin-defined command with the global hotkey registry.
// Called by the App.commands shim when a plugin calls addCommand().
function registerPluginCommand(cmd) {
  if (!cmd || !cmd.id || !cmd.name) return;
  window.registerCommand(cmd);
}

function unregisterPluginCommand(id) {
  window.unregisterCommand(id);
}

// Pure consent-gate selector (extracted from main.js _bootPlugins so the
// security invariant is headless-testable). Partitions the installed plugins
// into `enabledDirs` (load these) and `untrustedIds` (community plugins
// enabled in the synced .jasper/community-plugins.json but NOT per-device
// trusted — skip + notify the user). Core plugins bypass the gate (bundled,
// not synced user code). `isTrusted(vaultId, id) => Promise<bool>` is the
// per-device trust-store check (api.isPluginTrusted, resolving false when no
// vault is open or not running under Tauri). This is the RCE gate: a writable
// synced folder can enable a community plugin, but it stays un-loaded until an
// explicit per-device trust action.
async function _selectEnabledPlugins(installedPlugins, coreStates, communityIds, vaultId, isTrusted) {
  const enabledDirs = [];
  const untrustedIds = [];
  const seen = new Set();
  const communitySet = new Set(communityIds || []);
  // SECURITY: every plugin discovered on disk lives under the (possibly synced,
  // attacker-writable) vault's .jasper/plugins/, so NONE may bypass the trust
  // gate. Core plugins are bundled in the app, never loaded from the vault; a
  // vault folder named after a core id (e.g. plugins/graph) or a hostile
  // core-plugins.json entry must not grant execution. `coreStates` is kept in
  // the signature for call-site compatibility but is intentionally ignored.
  void coreStates;
  for (const p of installedPlugins || []) {
    // Defense in depth: the Rust scan already drops folders whose name differs
    // from manifest.id; never queue the same id twice either way.
    if (!p || seen.has(p.id)) continue;
    seen.add(p.id);
    if (communitySet.has(p.id)) {
      let trusted = false;
      if (vaultId) {
        try {
          trusted = await isTrusted(vaultId, p.id);
        } catch (err) {
          console.warn(`[plugins] trust check failed for ${p.id}, skipping:`, err);
        }
      }
      if (trusted) enabledDirs.push({ id: p.id, dir: p.dir });
      else untrustedIds.push(p.id);
    }
  }
  return { enabledDirs, untrustedIds };
}

// ── Attach to window ────────────────────────────────────────────────────

window._loadPlugins = loadPlugins;
window._ensurePluginVendorBundles = _ensurePluginVendorBundles;
window._selectEnabledPlugins = _selectEnabledPlugins;
window._unloadAllPlugins = unloadAllPlugins;
window._reloadPlugins = reloadPlugins;
window._loadedPluginIds = () => [..._loadedPlugins.keys()];
window._getLoadedPlugin = (id) => _loadedPlugins.get(id) || null;
window._getLoadedPluginsMap = () => Object.fromEntries(_loadedPlugins.entries());
// { stage, module?, message, name } for an enabled plugin that failed to load, else null.
// Absolute install folder for a plugin the loader instantiated (see _pluginAbsDirs).
window._pluginAbsDir = (id) => _pluginAbsDirs.get(id) || null;
window._pluginLoadError = (id) => {
  const e = _pluginLoadErrors.get(id);
  return e ? { ...e } : null;
};
window.registerPluginCommand = registerPluginCommand;
window.unregisterPluginCommand = unregisterPluginCommand;

// ── App-shim hook stubs ─────────────────────────────────────────────────
// The Obsidian shim (obsidian.js) reads several window.* hooks under
// `typeof === 'function'` guards (registerCommand, _getLeavesOfType,
// _metadataGetCache, etc.). Until a real implementation is wired, these
// explicit no-op stubs ensure plugin calls produce a predictable no-op PLUS
// a console.warn breadcrumb (instead of a silent no-op that hides the gap).
// Each guard (`if (typeof window.X !== 'function')`) means a future real
// implementation assigned elsewhere takes precedence — these only fill holes.

function _definePluginStub(name, fallback, fn) {
  if (typeof window[name] === 'function') return; // real impl already wired
  window[name] = function (...args) {
    console.warn(`[plugins] ${name} is a stub — not yet wired to a real implementation`);
    return typeof fn === 'function' ? fn(...args) : fallback;
  };
}

_definePluginStub('_getLeavesOfType', []);
_definePluginStub('_getRightLeaf', null);
_definePluginStub('_getLeaf', null);
_definePluginStub('_iterateRootLeaves', undefined, () => {});
_definePluginStub('_iterateAllLeaves', undefined, () => {});
_definePluginStub('_getActiveFile', null);
_definePluginStub('_getActiveViewOfType', null);
_definePluginStub('_metadataGetCache', null);
_definePluginStub('_metadataResolveLink', null);
_definePluginStub('_metadataGetBacklinks', { data: {} });
_definePluginStub('registerView', undefined, () => {});
