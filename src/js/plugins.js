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
  load() {
    if (this._loaded) return;
    this._loaded = true;
    // Return onload()'s value so a caller (plugin_loader's `await result`)
    // can await an async onload(). Without the return the loader always sees
    // undefined and never awaits.
    return this.onload();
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

  // Tracks an EventRef so it auto-unsubscribes on unload(). Accepted shapes
  // (defensive, since the Events/Vault/Workspace emitter classes this
  // pairs with are follow-on work): an object exposing offref(), or an
  // {e, offref} pair where e.offref(ref) is the real Obsidian shape.
  registerEvent(eventRef) {
    this.register(() => {
      if (!eventRef) return;
      if (typeof eventRef.offref === 'function') {
        eventRef.offref();
      } else if (eventRef.e && typeof eventRef.e.offref === 'function') {
        eventRef.e.offref(eventRef);
      }
    });
    return eventRef;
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

// Plugin: the class every discovered plugin's main.js default-exports a
// subclass of. Extends Component for the load/unload lifecycle and adds
// the Obsidian API surface enumerated in TODO.md §11's collapsed appendix.
class Plugin extends Component {
  constructor(app, manifest) {
    super();
    this.app = app;
    this.manifest = manifest;
  }

  // --- UI registration surface -------------------------------------
  // Each of these is namespaced with manifest.id (matching Obsidian) and
  // registers its own teardown via register()/addChild() so unload()
  // reverses it without the plugin author having to remember to.

  addRibbonIcon(icon, title, callback) {
    const el = document.createElement('div');
    el.className = `plugin-ribbon-icon plugin-${this.manifest?.id ?? 'unknown'}`;
    el.dataset.icon = icon;
    el.title = title;
    if (typeof callback === 'function') {
      this.registerDomEvent(el, 'click', callback);
    }
    this.app?.workspace?.leftRibbon?.addRibbonItemButton?.(this.manifest?.id, el);
    return el;
  }

  addStatusBarItem() {
    const el = document.createElement('div');
    el.className = `plugin-status-bar-item plugin-${this.manifest?.id ?? 'unknown'}`;
    this.register(() => el.remove());
    this.app?.statusBar?.registerStatusBarItem?.(el);
    return el;
  }

  addCommand(command) {
    const id = `${this.manifest?.id ?? 'plugin'}:${command?.id ?? ''}`;
    const namespaced = { ...command, id };
    this.app?.commands?.addCommand?.(namespaced);
    this.register(() => this.app?.commands?.removeCommand?.(id));
    return namespaced;
  }

  removeCommand(id) {
    this.app?.commands?.removeCommand?.(id);
  }

  addSettingTab(settingTab) {
    this.app?.setting?.addSettingTab?.(settingTab);
    this.register(() => this.app?.setting?.removeSettingTab?.(settingTab));
  }

  registerView(type, viewCreator) {
    this.app?.viewRegistry?.registerView?.(type, viewCreator);
    this.register(() => this.app?.viewRegistry?.unregisterView?.(type));
  }

  registerExtensions(extensions, type) {
    this.app?.viewRegistry?.registerExtensions?.(extensions, type);
    this.register(() => this.app?.viewRegistry?.unregisterExtensions?.(extensions));
  }

  registerMarkdownCodeBlockProcessor(language, handler) {
    return this.registerMarkdownPostProcessor((el, ctx) => {
      const blocks = el.querySelectorAll?.(`code.language-${language}`);
      blocks?.forEach((block) => handler(block.textContent, block, ctx));
    });
  }

  registerMarkdownPostProcessor(postProcessor) {
    this.app?.markdownPostProcessors?.push?.(postProcessor);
    this.register(() => {
      const list = this.app?.markdownPostProcessors;
      if (!list) return;
      const idx = list.indexOf(postProcessor);
      if (idx !== -1) list.splice(idx, 1);
    });
    return postProcessor;
  }

  // --- Persistence ---------------------------------------------------
  // Reads/writes <pluginDir>/data.json via the Tauri backend once
  // plugins.rs exposes read/write commands (follow-on bite). Until then
  // this resolves to null/void rather than throwing, so a plugin author
  // calling loadData() during onload() doesn't crash the loader.

  async loadData() {
    if (!this.manifest?.dir) return null;
    try {
      return await window.__TAURI__?.core?.invoke?.('read_plugin_data', {
        dir: this.manifest.dir,
      });
    } catch (err) {
      console.warn('[plugins] loadData() failed', err);
      return null;
    }
  }

  async saveData(data) {
    if (!this.manifest?.dir) return;
    try {
      await window.__TAURI__?.core?.invoke?.('write_plugin_data', {
        dir: this.manifest.dir,
        data,
      });
    } catch (err) {
      console.warn('[plugins] saveData() failed', err);
    }
  }
}
