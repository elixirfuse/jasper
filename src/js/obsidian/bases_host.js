/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/bases_host.js
   Draws the Bases views plugins register (registerBasesView) in a .base tab.
   workspace/bases_view.js asks here first; the notes are filtered and the
   formulas worked out in the page (bases_formula.js), not by query_base. One
   host per leaf, kept while the tab shows the same view, so a change in the
   vault updates it in place.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _basesHosts = new Map(); // leafId -> host
const _BASES_REQUERY_MS = 200;

// The parsed file, and the view a tab shows: the one picked, else the first.
function _readBase(text, viewName) {
  const doc = parseYaml(text) || {};
  const views = (Array.isArray(doc.views) ? doc.views : []).filter(v => v && typeof v === 'object');
  return { doc, views, raw: views.find(v => viewName && String(v.name ?? '') === viewName) || views[0] || null };
}

function _basesRegistration(type) {
  const views = window.__pluginApp?.viewRegistry?._basesViews;
  return views && Object.hasOwn(views, type) ? views[type] : null;
}

class _BasesHost {
  constructor(app, leafId, tab, registration, type) {
    Object.assign(this, { app, leafId, tab, registration, type, path: tab.path, seq: 0, unsaved: new Map() });
    this.el = document.createElement('div');
    this.el.className = 'bases-view';
    this.el.dataset.viewType = type;
    this.controller = new QueryController(app);
    this.controller.currentFile = app.vault.getFileByPath(tab.path);
    this.controller.selectView = name => this.selectView(name);
    this.controller.onConfigChanged = () => this.requery();
    const changed = () => this.requery();
    this.controller.registerEvent(app.metadataCache.on('changed', changed));
    for (const event of ['create', 'delete', 'rename']) this.controller.registerEvent(app.vault.on(event, changed));
    this.controller.load();
  }

  // Read the file, run the query and draw. False: the view the tab shows is
  // not of this type (any more).
  async show() {
    const seq = ++this.seq;
    const text = await this.app.vault.adapter.read(this.path);
    if (seq !== this.seq || this.gone) return true;
    const { doc, views, raw } = _readBase(text, this.tab._baseView);
    if (raw?.type !== this.type) return false;
    for (const [key, value] of this.unsaved) {
      if (value === null || value === undefined) delete raw[key]; else raw[key] = value;
    }
    const query = { formulas: doc.formulas || {}, properties: doc.properties || {}, views: [] };
    query.views = views.map(v => new BasesViewConfig(query, v, (key, value) => this.save(String(v.name ?? ''), key, value)));
    const config = query.views[views.indexOf(raw)];
    Object.assign(this.controller, {
      query, viewName: config.name, run: new _FormulaRun(this.app, query.formulas, this.controller.currentFile),
    });
    const { run } = this.controller;
    const entries = this.app.vault.getFiles().map(file => new BasesEntry(this.controller, file))
      .filter(e => run.matches(doc.filters, e) && run.matches(raw.filters, e));
    const properties = this.propertiesOf(entries, query.formulas);

    if (!this.view) {
      this.view = this.registration.factory(this.controller, this.el);
      this.controller.view = this.view;
      this.view.app ||= this.app;
      this.assign(config, properties, entries);
      this.view.load();
    } else {
      this.assign(config, properties, entries);
    }
    this.view.onDataUpdated?.();
    return true;
  }
  assign(config, properties, entries) {
    this.view.config = config;
    this.view.allProperties = properties;
    this.view.data = new BasesQueryResult(this.app, config, properties, entries);
  }
  propertiesOf(entries, formulas) {
    const names = new Set();
    for (const e of entries) {
      for (const k of Object.keys(this.app.metadataCache.getFileCache(e.file)?.frontmatter || {})) names.add(`note.${k}`);
    }
    return [
      ...Object.keys(_BASES_FILE_PROPERTIES).map(k => `file.${k}`),
      ...[...names].sort(),
      ...Object.keys(formulas).map(k => `formula.${k}`),
    ];
  }

  requery() {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => {
      if (this.gone) return;
      if (!this.el.isConnected) { _disposeBasesHost(this.leafId); return; }
      this.load();
    }, _BASES_REQUERY_MS);
  }
  async load() {
    try {
      if (await this.show()) return;
    } catch (err) {
      if (this.gone) return;
      console.warn('[plugins] Bases view:', err);
    }
    if (!this.gone) this.restart(); // another view, or shows what is wrong
  }
  restart() {
    _disposeBasesHost(this.leafId);
    _loadBaseTab(this.leafId, this.tab);
  }
  selectView(name) {
    if (!this.controller.query.views.some(v => v.name === name) || name === this.controller.viewName) return;
    this.tab._baseView = name;
    this.controller.viewName = name;
    this.controller.events.trigger('view-changed');
    this.restart();
  }

  // Obsidian writes the whole file again too, so comments in it are lost. Only
  // the keys that changed go in, over the text as it is on disk by then.
  save(viewName, key, value) {
    this.unsaved.set(key, value);
    this.saving = (this.saving || Promise.resolve()).then(async () => {
      if (!this.unsaved.size) return;
      const file = this.app.vault.getFileByPath(this.path);
      if (!file) return;
      const changes = new Map(this.unsaved);
      await this.app.vault.process(file, (text) => {
        const doc = parseYaml(text);
        const view = Array.isArray(doc?.views) ? doc.views.find(v => String(v?.name ?? '') === viewName) : null;
        if (!view) return text;
        for (const [k, v] of changes) {
          if (v === null || v === undefined) delete view[k]; else view[k] = v;
        }
        return stringifyYaml(doc);
      });
      for (const [k, v] of changes) if (this.unsaved.get(k) === v) this.unsaved.delete(k);
      this.controller.onConfigChanged();
    }).catch(err => console.warn('[plugins] Bases view: the settings were not saved', err));
  }

  dispose() {
    this.gone = true;
    clearTimeout(this.timer);
    try { this.view?.unload?.(); } catch (err) { console.warn('[plugins] Bases view:', err); }
    this.controller.unload();
    this.el.remove();
  }
}

function _disposeBasesHost(leafId) {
  const host = _basesHosts.get(leafId);
  if (!host) return;
  _basesHosts.delete(leafId);
  host.dispose();
}
window._disposeBasesHost = _disposeBasesHost;

// The tab is shown again: true when its plugin view is still up and follows.
window._refreshBasesHost = (leafId, tab) => {
  const host = _basesHosts.get(leafId);
  if (!host) return false;
  if (host.tab === tab && host.path === tab.path && host.el.isConnected && _basesRegistration(host.type) === host.registration) {
    host.requery();
    return true;
  }
  _disposeBasesHost(leafId);
  return false;
};

// Draws the tab's base when its view belongs to a plugin: resolves to true.
// false leaves it to Jasper; null at once when no plugin has a view.
window._openBasesHost = (leafId, tab, container, isStillActive) => {
  const registered = window.__pluginApp?.viewRegistry?._basesViews;
  if (!registered || !Object.keys(registered).length) return null;
  return _drawBasesHost(leafId, tab, container, isStillActive).catch((err) => {
    console.warn('[plugins] Bases view:', err);
    if (!isStillActive()) return true;
    _disposeBasesHost(leafId);
    container.textContent = I18n.t('bases.parse_error', { message: err?.message || String(err) });
    return true;
  });
};

async function _drawBasesHost(leafId, tab, container, isStillActive) {
  const app = window.__pluginApp;
  let type;
  try {
    type = _readBase(await app.vault.adapter.read(tab.path), tab._baseView).raw?.type;
  } catch (_) {
    return false; // Jasper's own view says what is wrong
  }
  const registration = typeof type === 'string' ? _basesRegistration(type) : null;
  if (!registration) return false;
  if (!isStillActive()) return true;
  _disposeBasesHost(leafId);
  const host = new _BasesHost(app, leafId, tab, registration, type);
  _basesHosts.set(leafId, host);
  container.replaceChildren(host.el);
  return host.show();
}

// A plugin registered or removed a view type: draw the open bases again that
// it concerns. At launch the tab is there before the plugin. Once for a plugin
// that registers several.
let _basesReloadTimer = 0;
window._basesViewsChanged = () => {
  clearTimeout(_basesReloadTimer);
  _basesReloadTimer = setTimeout(() => {
    if (!state?.workspace?.root) return;
    for (const leafId of getAllLeafIds(state.workspace.root)) {
      const leaf = findNodeById(state.workspace.root, leafId);
      const tab = leaf?.tabs?.find(t => t.id === leaf.activeTabId);
      if (tab?.type !== 'base') continue;
      const host = _basesHosts.get(leafId);
      if (host && _basesRegistration(host.type) === host.registration) continue;
      _disposeBasesHost(leafId);
      _loadBaseTab(leafId, tab);
    }
  }, 50);
};
