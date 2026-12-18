/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins.js
   Plugin system foundation: Obsidian-compatible Component/Plugin base
   classes (EH-0003 / TODO.md §11, evidence in
   reference/feature-map/cards/EH-0014-map-plugin-system-core-plugins-community-loader-manifest-ena.md).

   Scope of THIS file: the two base classes every plugin subclasses, and
   nothing else. The manifest scan (src-tauri/src/plugins.rs), the
   constrained require() resolver, and the `window.eval` loader that turns
   a discovered manifest into a live Plugin instance are explicitly
   follow-on work (see EH-0003 card description) — kept out of this file
   on purpose so a half-built loader doesn't get mistaken for a working one.

   Because there is no `app` singleton yet (Vault/Workspace/commands/
   setting-tab registries are also follow-on work), Plugin's registration
   methods below are forward-compatible stubs: they honor the exact
   TypeScript signatures from TODO.md §11's collapsed appendix, run their
   local bookkeeping (so unload() cleans up correctly once real registries
   exist), and defensively no-op through `this.app` when a registry isn't
   there yet rather than throwing.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Scrub a plugin's styles.css before injecting it as a <style> tag. Plugin CSS
// is untrusted (a synced/attacker-writable vault can plant it), and CSS is an
// exfil + spoof surface: url()/@import to a remote host leaks the fact-of-load
// (and referer) to that host, and can even beacon on hover via background-image.
// Neutralize the two remote-fetch vectors:
//   - @import rules (whole rule dropped)
//   - url(...) values whose target is remote (http:, https:, protocol-relative //)
// Local references (data:, jasper-vault:, relative, #fragments) are kept so
// plugins can still ship bundled assets.
// Primary layer is Rust: `read_plugin_file` returns styles.css already run
// through `jasper_ui::css::sanitize_css`. This JS pass is the second layer.
// ponytail: regex scrub, not a real CSS parser. It errs safe (a url() it can't
// classify is neutralized) and can't be fooled by CSS comments hiding a scheme
// because comments are stripped first. Upgrade to a tokenizing parser only if a
// real plugin needs richer url() support than this allows.
function _isSafeCssUrl(target) {
  const t = (target || '').trim();
  if (!t) return true;
  if (/^(https?:)?\/\//i.test(t)) return false;
  if (/^[a-z][a-z0-9+.-]*:/i.test(t) && !/^(data|jasper-vault):/i.test(t)) return false;
  return true;
}

function _sanitizePluginCss(css) {
  if (typeof css !== 'string') return '';
  // Strip comments first so `/* */`-obfuscated schemes can't slip through.
  let out = css.replace(/\/\*[\s\S]*?\*\//g, '');
  // Decode CSS hex escapes (`\69 mport`, `\75rl`) and backslash-escaped ASCII
  // letters so obfuscated `@import` / `url(...)` / `image-set(...)` are caught.
  out = out.replace(/\\([0-9a-fA-F]{1,6})\s?/g, (_, hex) => {
    const cp = parseInt(hex, 16);
    return (cp > 0 && cp <= 0x10ffff) ? String.fromCodePoint(cp) : '';
  });
  out = out.replace(/\\([a-zA-Z])/g, '$1');
  // Drop @import rules (both `;`-terminated and EOF-terminated).
  out = out.replace(/@import\b[^;]*(?:;|$)/gi, '/* @import removed by plugin CSS sanitizer */');
  // Neutralize remote/unknown-scheme url(...) targets (quoted or unquoted).
  out = out.replace(/url\(\s*(['"]?)([^'")]*)\1\s*\)/gi, (match, _quote, target) => (
    _isSafeCssUrl(target) ? match : "url('')"
  ));
  // Neutralize bare quoted URLs inside image-set(...).
  out = out.replace(/image-set\(([^)]*)\)/gi, (match, inner) => (
    'image-set(' + inner.replace(/(['"])([^'"]*)\1/g, (qMatch, q, target) => (
      _isSafeCssUrl(target) ? qMatch : `${q}${q}`
    )) + ')'
  ));
  return out;
}

// Component: the base lifecycle/teardown primitive every Plugin (and any
// child component a plugin creates) extends. Mirrors Obsidian's Component
// 1:1 — see EH-0014 card notes "Bite 2" for the observed method list.
class Component {
  constructor() {
    this._loaded = false;
    // Stack of teardown closures queued by register()/registerEvent()/
    // registerDomEvent()/registerInterval(). unload() drains this LIFO
    // (reverse registration order) so a later registration that depends on
    // an earlier one (e.g. a DOM listener added after its element was
    // created) tears down before the thing it depends on.
    this._events = [];
    // Child components added via addChild(); unload() recurses into these
    // (also LIFO) before draining its own _events.
    this._children = [];
  }

  // Lifecycle hooks. No-op by default — a concrete Plugin/Component
  // overrides these. onload() may return a Promise (Obsidian allows an
  // async onload); callers that need to await it should await load().
  onload() {}
  onunload() {}

  // Marks this component loaded and runs onload(). Idempotent: calling
  // load() twice without an intervening unload() is a no-op, matching
  // Obsidian (addChild() calls this on an already-loaded parent's children
  // without double-firing onload()).
  //
  // Obsidian's Component.load() is synchronous (onload is called but not
  // awaited — async onload is only awaited by Plugin.load()).
  load() {
    if (this._loaded) return;
    this._loaded = true;
    this.onload();
    // Load all children that were added before this component finished
    // loading (Plugin.load() also loads children, but that's the Plugin
    // override — Component.load() handles the base case).
    for (const child of this._children.slice()) {
      child.load();
    }
  }

  // Reverses load(): recurses into children, drains queued teardown
  // closures (both LIFO — see field comments above), then calls
  // onunload(). Idempotent, and safe to call on a never-loaded component.
  unload() {
    if (!this._loaded) return;
    this._loaded = false;
    while (this._children.length) {
      const child = this._children.pop();
      try {
        child.unload();
      } catch (err) {
        console.error('[plugins] child.unload() threw', err);
      }
    }
    while (this._events.length) {
      const teardown = this._events.pop();
      try {
        teardown();
      } catch (err) {
        console.error('[plugins] register() teardown threw', err);
      }
    }
    try {
      this.onunload();
    } catch (err) {
      console.error('[plugins] onunload() threw', err);
    }
  }

  // Queues an arbitrary teardown callback to run on unload(). This is the
  // primitive every other register*() helper below is built on.
  register(callback) {
    if (typeof callback === 'function') this._events.push(callback);
  }

  // Tracks an EventRef so it auto-unsubscribes on unload(). Obsidian's
  // shape: eventRef = { e: emitter, offref(eventRef) }. Jasper's Events
  // class matches this via the `ctx`-carrying listener entries.
  registerEvent(eventRef) {
    if (!eventRef) return eventRef;
    this.register(() => {
      if (eventRef.e && typeof eventRef.e.offref === 'function') {
        // Obsidian shape: emitter.offref(eventRef)
        eventRef.e.offref(eventRef);
      } else if (typeof eventRef.offref === 'function') {
        // Plain shape: eventRef.offref()
        eventRef.offref();
      }
    });
    return eventRef;
  }

  // Tracks a scope-registered callback so it auto-unregisters on unload().
  // Obsidian shape: eventRef = { scope, unregister(eventRef) }.
  registerScopeEvent(eventRef) {
    if (!eventRef) return;
    this.register(() => {
      if (eventRef.scope && typeof eventRef.scope.unregister === 'function') {
        eventRef.scope.unregister(eventRef);
      }
    });
  }

  // addEventListener + auto removeEventListener on unload().
  registerDomEvent(el, event, callback, options) {
    if (!el || typeof el.addEventListener !== 'function') return;
    el.addEventListener(event, callback, options);
    this.register(() => el.removeEventListener(event, callback, options));
  }

  // Tracks a setInterval id so it auto-clearInterval on unload(). Returns
  // the id unchanged (matches Obsidian: callers pass setInterval(...)'s
  // return value straight through).
  registerInterval(id) {
    this.register(() => clearInterval(id));
    return id;
  }

  // Adds and immediately loads (if this parent is already loaded) a child
  // component; unload() recurses into it. Returns the child for chaining.
  addChild(component) {
    this._children.push(component);
    if (this._loaded) component.load();
    return component;
  }

  // Removes and unloads a child component ahead of the parent's own
  // unload(). No-op if the component isn't a tracked child.
  removeChild(component) {
    const idx = this._children.indexOf(component);
    if (idx !== -1) {
      this._children.splice(idx, 1);
      // Unload ONLY a child this parent actually tracks — calling unload()
      // unconditionally would tear down a component another parent owns.
      component.unload();
    }
    return component;
  }
}

// The folder the Rust plugin-file commands take: absolute, recorded by the
// loader (plugin_loader.js _pluginAbsDirs). `manifest.dir` is vault-relative
// like Obsidian's; it is only the fallback, for a Plugin built outside the
// loader with an absolute dir.
function _pluginDiskDir(plugin) {
  const id = plugin?.manifest?.id;
  return (id && typeof window._pluginAbsDir === 'function' && window._pluginAbsDir(id))
    || plugin?.manifest?.dir || '';
}

// Plugin: the class every discovered plugin's main.js default-exports a
// subclass of. Extends Component for the load/unload lifecycle and adds
// the Obsidian API surface enumerated in TODO.md §11's collapsed appendix.
class Plugin extends Component {
  constructor(app, manifest) {
    super();
    this.app = app;
    this.manifest = manifest;
    this.settingTab = null;
    // Tracks the last mtime of data.json so onConfigFileChange callbacks
    // (watched by Jasper when the plugin root dir changes) can dedupe.
    this._lastDataModifiedTime = 0;
    // Set by the loader when the user explicitly disables the plugin
    // (vs. unload during vault close).
    this._userDisabled = false;
  }

  // Override Component.load() to await onload() before loading children,
  // matching Obsidian's async Plugin.load().
  async load() {
    if (this._loaded) return;
    this._loaded = true;
    await this.onload();
    for (const child of this._children.slice()) {
      child.load();
    }
  }

  // Auto-load <pluginDir>/styles.css into a <style id="plugin-css-<id>">,
  // removed on unload. Called by the loader after successful instantiation.
  // Matches Obsidian (EH-0014 bite 2, method #19).
  async loadCSS() {
    const dir = _pluginDiskDir(this);
    if (!dir) return;
    try {
      const css = await _readPluginFile(dir, 'styles.css');
      if (!css) return;
      const style = document.createElement('style');
      style.id = `plugin-css-${this.manifest.id}`;
      style.textContent = _sanitizePluginCss(css);
      // Insert before customCss.styleEl to let themes override plugin CSS.
      const customCssEl = document.getElementById('app-theme-style');
      if (customCssEl && customCssEl.parentNode) {
        customCssEl.parentNode.insertBefore(style, customCssEl);
      } else {
        document.head.appendChild(style);
      }
      this.register(() => style.remove());
    } catch (_) {
      // styles.css is optional — a missing file is not an error.
    }
  }

  // Called by the settings panel when the user toggles the plugin ON.
  // Plugins override this to re-run setup that was torn down by
  // onUserDisable(). Default no-op.
  onUserEnable() {}

  // Called by the settings panel before the user toggles the plugin OFF.
  // Plugins override this to persist state or show a confirm dialog.
  // Default no-op.
  onUserDisable() {}

  // --- UI registration surface -------------------------------------
  // Each of these is namespaced with manifest.id (matching Obsidian) and
  // registers its own teardown via register()/addChild() so unload()
  // reverses it without the plugin author having to remember to.

  addRibbonIcon(icon, title, callback) {
    // Same element/class as Jasper's built-in rail buttons so it inherits
    // their styling and keyboard focus.
    const el = document.createElement('button');
    el.type = 'button';
    el.className = `ribbon-icon plugin-ribbon-icon side-dock-ribbon-action plugin-${this.manifest?.id ?? 'unknown'}`;
    el.dataset.icon = icon;
    el.title = title;
    el.setAttribute('aria-label', title || icon || '');
    if (typeof setIcon === 'function') setIcon(el, icon);
    // Obsidian ships Lucide icon ids ('dice', 'star') that Jasper doesn't
    // bundle; only addIcon()-registered ids resolve. Fall back to a letter so
    // the button is never invisible.
    if (!el.firstChild) {
      el.textContent = String(title || icon || '?').trim().charAt(0).toUpperCase() || '?';
    }
    if (typeof callback === 'function') {
      this.registerDomEvent(el, 'click', callback);
    }
    this.app?.workspace?.leftRibbon?.addRibbonItemButton?.(this.manifest?.id, el);
    this.register(() => {
      this.app?.workspace?.leftRibbon?.removeRibbonItemButton?.(this.manifest?.id, el);
      el.remove();
    });
    return el;
  }

  addStatusBarItem() {
    const el = document.createElement('div');
    el.className = `plugin-status-bar-item status-bar-item plugin-${this.manifest?.id ?? 'unknown'}`;
    this.register(() => el.remove());
    this.app?.statusBar?.registerStatusBarItem?.(el);
    return el;
  }

  addCommand(command) {
    const id = `${this.manifest?.id ?? 'plugin'}:${command?.id ?? ''}`;
    // Obsidian shows "<Plugin name>: <command name>" in the palette.
    const pluginName = this.manifest?.name;
    const name = (pluginName && command?.name && !String(command.name).startsWith(`${pluginName}: `))
      ? `${pluginName}: ${command.name}`
      : command?.name;
    const namespaced = { ...command, id, name };
    this.app?.commands?.addCommand?.(namespaced);
    this.register(() => this.app?.commands?.removeCommand?.(id));
    return namespaced;
  }

  removeCommand(id) {
    const prefix = this.manifest?.id ? `${this.manifest.id}:` : '';
    const fullId = (prefix && id && !String(id).startsWith(prefix)) ? `${prefix}${id}` : id;
    this.app?.commands?.removeCommand?.(fullId);
  }

  addSettingTab(settingTab) {
    this.settingTab = settingTab;
    this.app?.setting?.addSettingTab?.(settingTab);
    this.register(() => {
      this.app?.setting?.removeSettingTab?.(settingTab);
      this.settingTab = null;
    });
  }

  registerView(type, viewCreator) {
    this.app?.viewRegistry?.registerView?.(type, viewCreator);
    this.register(() => this.app?.viewRegistry?.unregisterView?.(type));
  }

  registerExtensions(extensions, type) {
    this.app?.viewRegistry?.registerExtensions?.(extensions, type);
    this.register(() => this.app?.viewRegistry?.unregisterExtensions?.(extensions));
  }

  // Obsidian contract: handler(source, el, ctx) receives a fresh container
  // div that REPLACES the <pre>, not the <code> element itself.
  registerMarkdownCodeBlockProcessor(language, handler, sortOrder) {
    const lang = String(language ?? '');
    const esc = (typeof CSS !== 'undefined' && CSS.escape) ? CSS.escape(lang) : lang.replace(/[^\w-]/g, '\\$&');
    const processor = (el, ctx) => {
      const blocks = el.querySelectorAll?.(`code.language-${esc}`);
      blocks?.forEach((block) => {
        const source = block.textContent;
        const pre = block.parentElement?.tagName === 'PRE' ? block.parentElement : block;
        const container = document.createElement('div');
        container.className = `block-language-${lang}`;
        pre.replaceWith(container);
        try {
          const r = handler(source, container, ctx);
          if (r && typeof r.catch === 'function') r.catch(err => console.error(`[plugins] code block processor (${lang}) threw`, err));
        } catch (err) {
          console.error(`[plugins] code block processor (${lang}) threw`, err);
        }
      });
    };
    // Live Preview renders only fences whose language has a processor, and
    // runs only that processor (postprocessors.js _renderPluginCodeBlock).
    processor.codeBlockLanguage = lang;
    return this.registerMarkdownPostProcessor(processor, sortOrder);
  }

  registerMarkdownPostProcessor(postProcessor, sortOrder) {
    if (typeof postProcessor !== 'function') return postProcessor;
    if (typeof sortOrder === 'number') {
      try { postProcessor.sortOrder = sortOrder; } catch (_) {}
    }
    this.app?.markdownPostProcessors?.push?.(postProcessor);
    window._rerenderOpenReadingViews?.();
    this.register(() => {
      const list = this.app?.markdownPostProcessors;
      if (!list) return;
      const idx = list.indexOf(postProcessor);
      if (idx !== -1) list.splice(idx, 1);
      window._rerenderOpenReadingViews?.();
    });
    return postProcessor;
  }

  // Registers a CodeMirror 6 extension on all editor views.
  // Matches Obsidian (EH-0014 bite 2, method #15).
  registerEditorExtension(ext) {
    this.app?.workspace?.registerEditorExtension?.(ext);
    this.register(() => this.app?.workspace?.unregisterEditorExtension?.(ext));
  }

  // Registers an editor suggest provider for autocomplete in the editor.
  // Matches Obsidian (EH-0014 bite 2, method #16).
  registerEditorSuggest(suggest) {
    this.app?.workspace?.editorSuggest?.addSuggest?.(suggest);
    this.register(() => this.app?.workspace?.editorSuggest?.removeSuggest?.(suggest));
  }

  // Registers a hover link source that populates the page-preview on hover.
  // Matches Obsidian (EH-0014 bite 2, method #17).
  registerHoverLinkSource(source, displayText) {
    this.app?.workspace?.hoverLinkSources?.push?.({ source, displayText });
    this.register(() => {
      const list = this.app?.workspace?.hoverLinkSources;
      if (!list) return;
      const idx = list.findIndex(e => e.source === source);
      if (idx !== -1) list.splice(idx, 1);
    });
  }

  // Registers a handler for obsidian:// protocol links.
  // Matches Obsidian (EH-0014 bite 2, method #17).
  registerObsidianProtocolHandler(action, handler) {
    const handlers = this.app?.workspace?.protocolHandlers;
    handlers?.set?.(action, handler);
    this.register(() => { if (handlers?.get?.(action) === handler) handlers.delete(action); });
  }

  // Registers a CLI command handler for the CLI/TUI daemon. Documented
  // Obsidian signature (1.12.2): (command, description, flags, handler) where
  // flags is a CliFlags record (or null) describing the accepted flags and
  // handler receives CliData and returns the response string. Jasper's CLI
  // daemon has no JS-side dispatch today, so a registration is validated and
  // recorded but never invoked. The registry lives on the app because command
  // ids are global: Obsidian throws when a command is already registered.
  registerCliHandler(command, description, flags, handler) {
    if (typeof command !== 'string' || !command) {
      throw new Error('registerCliHandler: command must be a non-empty string');
    }
    if (flags != null && typeof flags !== 'object') {
      throw new Error('registerCliHandler: flags must be a CliFlags record or null');
    }
    if (typeof handler !== 'function') {
      throw new Error('registerCliHandler: handler must be a function');
    }
    const owner = this.app || this; // app-less Plugin (fixtures): per-plugin
    owner._cliHandlers ||= new Map();
    if (owner._cliHandlers.has(command)) {
      throw new Error(`registerCliHandler: command "${command}" is already registered`);
    }
    owner._cliHandlers.set(command, { description, flags, handler, pluginId: this.manifest?.id ?? null });
    this.register(() => owner._cliHandlers.delete(command));
  }

  // Registers a view type for .base database views. Returns false when the id
  // is taken or the registration has no factory.
  registerBasesView(viewId, registration) {
    const added = this.app?.viewRegistry?.registerBasesView?.(viewId, registration) === true;
    if (added) this.register(() => this.app?.viewRegistry?.unregisterBasesView?.(viewId));
    return added;
  }

  // Registers an in-memory property type (Obsidian 1.16+; cleaned up on unload
  // without persisting to types.json).
  registerPropertyType(name, type) {
    if (typeof name !== 'string' || !name.trim() || typeof type !== 'string' || !type.trim()) return;
    this.app?.metadataTypeManager?.registerPropertyType?.(name, type);
    this.register(() => this.app?.metadataTypeManager?.unregisterPropertyType?.(name, type));
  }

  // Registers a CodeMirror lifecycle callback. This is a no-op shim; real
  // CM6 integration is managed through registerEditorExtension().
  // Matches Obsidian (EH-0014 bite 2, method #17).
  registerCodeMirror(_cb) {
    // No-op: Obsidian deprecated this in favor of registerEditorExtension.
  }

  // Registers a global function accessible from the console.
  // Matches Obsidian (EH-0014 bite 2, method #17).
  registerGlobalFunc(name, fn) {
    // Restore (not delete) on unload so a plugin reusing a Jasper global's name
    // doesn't strip that global from the app.
    const had = Object.prototype.hasOwnProperty.call(window, name);
    const prev = window[name];
    window[name] = fn;
    this.register(() => {
      if (window[name] !== fn) return; // someone else replaced it since
      if (had) window[name] = prev;
      else delete window[name];
    });
  }

  // Registers an instance-scoped function on the plugin instance.
  // Matches Obsidian (EH-0014 bite 2, method #17).
  registerInstanceFunc(name, fn) {
    this[name] = fn;
    this.register(() => { delete this[name]; });
  }

  // --- Persistence ---------------------------------------------------
  // Reads/writes <pluginDir>/data.json via the Tauri backend.
  // Mirrors Obsidian's app.vault.readPluginData / writePluginData.

  async loadData() {
    const dir = _pluginDiskDir(this);
    if (!dir) return null;
    try {
      return await window.__TAURI__?.core?.invoke?.('read_plugin_data', { dir });
    } catch (err) {
      console.warn('[plugins] loadData() failed', err);
      return null;
    }
  }

  async saveData(data) {
    const dir = _pluginDiskDir(this);
    if (!dir) return;
    const write = () => window.__TAURI__?.core?.invoke?.('write_plugin_data', { dir, data });
    try {
      // Chained per plugin so two saves land in call order, and so a vault
      // switch (waitForPendingWrites) waits for a save made in onunload.
      // Guarded typeof: some fixtures load this file without api.js.
      if (typeof _serialWrite === 'function') {
        await _serialWrite(`.jasper/plugins/${dir}/data.json`, write);
      } else {
        await write();
      }
    } catch (err) {
      // Rethrow (Obsidian rejects too): swallowing makes the plugin believe
      // its settings were persisted when they weren't.
      console.warn('[plugins] saveData() failed', err);
      throw err;
    }
  }
}

// ── Internal helper ─────────────────────────────────────────────────────

// Default file reader for Plugin.loadCSS(). plugin_loader.js overrides this
// with its Tauri-backed version (`read_plugin_file` command). The default
// resolves null so headless tests and early-load windows don't error.
let __pluginFileReader = null;
async function _readPluginFile(dir, filename) {
  if (__pluginFileReader) return __pluginFileReader(dir, filename);
  return null;
}

// ── Attach to window ────────────────────────────────────────────────────

window.Component = Component;
window.Plugin = Plugin;
// Expose the reader setter so plugin_loader.js can wire the Tauri-backed
// reader once it initializes (it loads after plugins.js in index.html).
window.__setPluginFileReader = function (reader) { __pluginFileReader = reader; };
