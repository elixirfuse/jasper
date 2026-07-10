/* ═══════════════════════════════════════════════════════
   JASPER UI — plugin_loader.js
   Plugin eval loader: reads a plugin's main.js from disk, evaluates it
   in a controlled context where `require('obsidian')` returns the
   Obsidian API shim (obsidian.js), instantiates the Plugin subclass,
   calls onload(), and manages teardown on vault close.

   Security model (2026-07-09 hardening):
   - Only plugins the user explicitly enabled in Settings are loaded.
     Community plugins from synced enable-state are NEVER auto-loaded
     without per-device user consent.
   - The eval context inherits the webview origin (tauri://localhost)
     which already has full IPC access — plugin code runs at the same
     privilege level as Jasper's own frontend code. This is the same
     trust model as Obsidian Desktop.
   - Plugin CSS (styles.css) is injected as a <style> tag scoped to
     the plugin's id so it can be removed on unload.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Plugin registry ─────────────────────────────────────────────────────

// Map of plugin id -> live Plugin instance, populated by loadPlugins().
// Used by the unload path to reverse teardown in reverse load order.
const _loadedPlugins = new Map();

// Track which plugin ids are currently loading (to prevent double-load
// from concurrent calls).
const _loadingPlugins = new Set();

// ── Public API ──────────────────────────────────────────────────────────

// Load every plugin whose id is in `enabledIds` (from core or community
// enable-state). Plugins are loaded in order — each onload() is awaited
// before the next starts. After all plugins load, the "plugin-load"
// event is emitted on the App so the UI can show ribbon icons.
//
// `pluginDirs`: array of { id, dir } from list_plugins (the manifest scan),
// filtered to only those whose id appears in enabledIds.
async function loadPlugins(pluginDirs, app) {
  // Sort by id for deterministic load order.
  const sorted = [...pluginDirs].sort((a, b) => a.id.localeCompare(b.id));

  for (const { id, dir } of sorted) {
    if (_loadedPlugins.has(id)) continue;
    if (_loadingPlugins.has(id)) continue;
    await _loadOnePlugin(id, dir, app);
  }

  // Emit plugin-load event
  if (typeof app?.workspace?.onLayoutReady === 'function') {
    app.workspace.onLayoutReady(() => {
      app.vault.trigger('plugin-load');
    });
  }
}

// Unload every loaded plugin in reverse order (matching Obsidian:
// last-in-first-out). Calls onunload(), then the Component unload chain
// (children, events, intervals). Clears CSS injection.
async function unloadAllPlugins(app) {
  const ids = [..._loadedPlugins.keys()].reverse();
  for (const id of ids) {
    await _unloadOnePlugin(id);
  }
  app._teardownPluginRegistrations();
}

// Reload all plugins: unload everything, then reload only those in
// enabledIds. Used when the user changes enable-state in Settings.
async function reloadPlugins(pluginDirs, app) {
  await unloadAllPlugins(app);
  await loadPlugins(pluginDirs, app);
}

// ── Single-plugin load/unload ───────────────────────────────────────────

async function _loadOnePlugin(id, dir, app) {
  _loadingPlugins.add(id);

  try {
    // 1. Read main.js from the plugin directory.
    const code = await _readPluginFile(dir, 'main.js');
    if (!code) {
      console.warn(`[plugins] ${id}: no main.js found, skipping`);
      return;
    }

    // 2. Read manifest.json for metadata.
    let manifest;
    try {
      const raw = await _readPluginFile(dir, 'manifest.json');
      manifest = raw ? JSON.parse(raw) : null;
    } catch (_) {
      manifest = null;
    }

    // 3. Evaluate the plugin code. The code should export a Plugin
    //    subclass via module.exports (CommonJS) or a default export.
    const pluginDir = dir;
    const PluginClass = _evalPlugin(code, id, pluginDir);

    if (!PluginClass || typeof PluginClass !== 'function') {
      console.warn(`[plugins] ${id}: main.js did not export a Plugin class, got ${typeof PluginClass}`);
      return;
    }

    // 4. Instantiate BEFORE injecting CSS so a throwing constructor never
    //    leaves an orphaned <style id="plugin-css-{id}"> behind: on a throw
    //    the instance never enters _loadedPlugins, so the catch below can't
    //    reach _unloadOnePlugin/_removePluginCss. Injecting only after a
    //    successful `new` keeps the style tag's lifetime tied to a tracked
    //    instance (and a reloadPlugins cycle unloads first, which removes it).
    const instance = new PluginClass(app, {
      ...manifest,
      id,
      dir,
    });

    // 5. Inject styles.css if it exists (now that instantiation succeeded).
    await _injectPluginCss(id, dir);

    _loadedPlugins.set(id, instance);

    try {
      const result = instance.load();
      if (result && typeof result.then === 'function') {
        await result;
      }
      console.log(`[plugins] loaded: ${id} (${manifest?.name || id})`);
    } catch (err) {
      console.error(`[plugins] ${id}: onload() threw`, err);
      // Don't unload — the plugin's register() calls before the throw
      // are already queued. Let the plugin stay loaded with whatever
      // it managed to register.
    }
  } catch (err) {
    console.error(`[plugins] ${id}: failed to load`, err);
  } finally {
    _loadingPlugins.delete(id);
  }
}

async function _unloadOnePlugin(id) {
  const instance = _loadedPlugins.get(id);
  if (!instance) return;
  _loadedPlugins.delete(id);

  try {
    instance.unload();
  } catch (err) {
    console.error(`[plugins] ${id}: onunload() threw`, err);
  }

  // Remove injected CSS.
  _removePluginCss(id);

  console.log(`[plugins] unloaded: ${id}`);
}

// ── Code evaluation ─────────────────────────────────────────────────────

// Evaluates a plugin's main.js source text and returns the exported class.
// Uses a Controlled Function constructor for evaluation (inheriting the
// webview origin's privileges — no sandboxing beyond what the webview
// origin already grants).
//
// The plugin code runs in an IIFE that receives:
//   module  — CommonJS module object (plugin sets module.exports)
//   exports — alias for module.exports
//   require — function that, when called as require('obsidian'), returns
//             the Obsidian API shim (window.__obsidianModule).
function _evalPlugin(code, id, pluginDir) {
  const module = { exports: {} };
  const exports = module.exports;

  const require = function (name) {
    if (name === 'obsidian') {
      return window.__obsidianModule;
    }
    // Future: add support for other modules (e.g. @codemirror/*).
    throw new Error(`[plugins] ${id}: require('${name}') is not supported`);
  };

  // Wrap the plugin code in an IIFE so `module`, `exports`, and
  // `require` are available. The code runs at webview origin privilege.
  const wrapped = `(function(module,exports,require,console,setTimeout,setInterval,clearTimeout,clearInterval,Promise,Array,Object,String,Number,Boolean,RegExp,Error,Date,JSON,Math,parseInt,parseFloat,isNaN,isFinite,undefined){"use strict";\n${code}\nreturn module.exports;})`;

  try {
    // Use indirect eval through Function to get the module's export.
    const fn = (0, eval)(wrapped);
    const result = fn(
      module, exports, require,
      console, setTimeout, setInterval, clearTimeout, clearInterval,
      Promise, Array, Object, String, Number, Boolean, RegExp, Error,
      Date, JSON, Math, parseInt, parseFloat, isNaN, isFinite,
      undefined
    );
    return result || module.exports;
  } catch (err) {
    console.error(`[plugins] ${id}: eval failed`, err);
    throw err;
  }
}

// ── CSS injection ───────────────────────────────────────────────────────

async function _injectPluginCss(id, dir) {
  try {
    const css = await _readPluginFile(dir, 'styles.css');
    if (!css) return;

    const style = document.createElement('style');
    style.id = `plugin-css-${id}`;
    style.textContent = css;
    document.head.appendChild(style);
  } catch (err) {
    // CSS is optional — a missing or broken styles.css is not an error.
    console.warn(`[plugins] ${id}: styles.css failed to load`, err);
  }
}

function _removePluginCss(id) {
  const el = document.getElementById(`plugin-css-${id}`);
  if (el) el.remove();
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

// ── Plugin command hooks (called by Jasper's hotkey/command system) ────

// Register a plugin-defined command with the global hotkey registry.
// Called by the App.commands shim when a plugin calls addCommand().
function registerPluginCommand(cmd) {
  if (!cmd || !cmd.id || !cmd.name) return;
  // Register in the global command registry (hotkeys.js) so the command
  // palette can find and invoke it.
  if (typeof window.registerCommand === 'function') {
    window.registerCommand(cmd);
  }
}

function unregisterPluginCommand(id) {
  if (typeof window.unregisterCommand === 'function') {
    window.unregisterCommand(id);
  }
}

// ── Attach to window ────────────────────────────────────────────────────

window._loadPlugins = loadPlugins;
window._unloadAllPlugins = unloadAllPlugins;
window._reloadPlugins = reloadPlugins;
window._loadedPluginIds = () => [..._loadedPlugins.keys()];
window.registerPluginCommand = registerPluginCommand;
window.unregisterPluginCommand = unregisterPluginCommand;
