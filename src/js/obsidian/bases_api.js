/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/bases_api.js
   Part of the Obsidian API shim: what a plugin's Bases view gets to work
   with (BasesEntry, BasesQueryResult, BasesViewConfig, BasesView).
   bases_host.js fills them. Loads after bases_formula.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _BASES_PROPERTY_TYPES = ['note', 'file', 'formula'];

// 'note.status' -> { type, name }. A name without a type is a note property.
function parsePropertyId(id) {
  const text = String(id ?? '');
  const dot = text.indexOf('.');
  const type = text.slice(0, dot);
  if (dot > 0 && _BASES_PROPERTY_TYPES.includes(type)) return { type, name: text.slice(dot + 1) };
  return { type: 'note', name: text };
}

function _propertyId(id) {
  const { type, name } = parsePropertyId(id);
  return `${type}.${name}`;
}

const _BASES_FILE_PROPERTIES = {
  file: (file, app) => new FileValue(app, file),
  name: file => new StringValue(file.name),
  fullname: file => new StringValue(file.name),
  basename: file => new StringValue(file.basename),
  path: file => new StringValue(file.path),
  folder: file => new StringValue(file.parent?.path === '/' ? '' : (file.parent?.path || '')),
  ext: file => new StringValue(file.extension),
  size: file => new NumberValue(file.stat?.size ?? 0),
  ctime: file => new DateValue(new Date(file.stat?.ctime ?? 0), true),
  mtime: file => new DateValue(new Date(file.stat?.mtime ?? 0), true),
  tags: (file, app, cache) => new ListValue([...new Set((cache && getAllTags(cache)) || [])], t => new TagValue(t)),
  links: (file, app, cache) => new ListValue([...(cache?.links || []), ...(cache?.frontmatterLinks || [])]
    .map(l => new LinkValue(app, l.link, file.path))),
  embeds: (file, app, cache) => new ListValue((cache?.embeds || []).map(l => new LinkValue(app, l.link, file.path))),
  properties: (file, app, cache) => new ObjectValue({ ...(cache?.frontmatter || {}) }, v => _toValue(v, app, file.path)),
};

// One row. `ctx` needs only `app`; TaskNotes builds entries of its own.
// Formulas have a value when it is a QueryController.
class BasesEntry {
  constructor(ctx, file) {
    this.ctx = ctx;
    this.app = ctx?.app || window.__pluginApp;
    this.file = file;
  }
  // null when the note does not have the property.
  getValue(propertyId) {
    const { type, name } = parsePropertyId(propertyId);
    const cache = this.app.metadataCache.getFileCache(this.file);
    if (type === 'file') {
      return Object.hasOwn(_BASES_FILE_PROPERTIES, name) ? _BASES_FILE_PROPERTIES[name](this.file, this.app, cache) : null;
    }
    if (type === 'formula') {
      const run = this.ctx?.run;
      if (!run) return null;
      try {
        const value = run.read(name, this);
        return value instanceof NullValue ? null : value;
      } catch (_) { return null; } // a formula with a mistake has no value
    }
    const fm = cache?.frontmatter;
    if (!fm) return null;
    const key = Object.hasOwn(fm, name) ? name : Object.keys(fm).find(k => k.toLowerCase() === name.toLowerCase());
    return key === undefined || fm[key] === null || fm[key] === undefined ? null : _toValue(fm[key], this.app, this.file.path);
  }
}

class BasesEntryGroup {
  constructor(entries, key) {
    this.entries = entries;
    this.key = key;
  }
  hasKey() { return !!this.key && !(this.key instanceof NullValue); }
}

// Missing values go last in both directions.
function _orderEntries(sort) {
  const keys = sort.map(s => ({ property: s.property, sign: s.direction === 'DESC' ? -1 : 1 }));
  return (a, b) => {
    for (const { property, sign } of keys) {
      const x = a.getValue(property);
      const y = b.getValue(property);
      if (!x || !y) {
        if (!x && !y) continue;
        return x ? -1 : 1;
      }
      const c = _compareValues(x, y);
      if (c) return c * sign;
    }
    return 0;
  };
}

class BasesQueryResult {
  constructor(app, config, properties, entries) {
    this.app = app;
    this.config = config;
    this.allProperties = properties || [];
    const sort = config?.getSort?.() || [];
    const rows = [...(entries || [])].sort(_orderEntries(sort.length ? sort : [{ property: 'file.name', direction: 'ASC' }]));
    const limit = config?.getLimit?.() || 0;
    this.data = limit > 0 ? rows.slice(0, limit) : rows;
  }
  get properties() { return this.config?.getOrder?.() || []; }
  // One group without a key when the view groups by nothing.
  get groupedData() {
    if (this._grouped) return this._grouped;
    const groupBy = this.config?.groupBy;
    if (!groupBy) return (this._grouped = [new BasesEntryGroup(this.data)]);
    const groups = new Map();
    const none = new BasesEntryGroup([], NullValue.value);
    for (const entry of this.data) {
      const key = entry.getValue(groupBy.property);
      if (!key) { none.entries.push(entry); continue; }
      const id = `${key.constructor.type}:${key}`;
      if (!groups.has(id)) groups.set(id, new BasesEntryGroup([], key));
      groups.get(id).entries.push(entry);
    }
    const sign = groupBy.direction === 'DESC' ? -1 : 1;
    const out = [...groups.values()].sort((a, b) => sign * _compareValues(a.key, b.key));
    if (none.entries.length) out.push(none);
    return (this._grouped = out);
  }
  // Summaries are only worked out for Jasper's own table, in Rust.
  getSummaryValue(_controller, _entries, _property, _summaryKey) { return NullValue.value; }
}

// One entry of `views:` in the .base file. `save(key, value)` writes it back.
class BasesViewConfig {
  constructor(query, data, save) {
    this.query = query;
    this.data = data;
    this._save = save;
  }
  get name() { return String(this.data.name ?? ''); }
  get type() { return String(this.data.type ?? ''); }
  get groupBy() {
    const g = this.data.groupBy;
    const property = typeof g === 'string' ? g : g?.property;
    if (!property) return null;
    return { property: _propertyId(property), direction: String(g.direction || 'ASC').toUpperCase() === 'DESC' ? 'DESC' : 'ASC' };
  }
  get(key) { return Object.hasOwn(this.data, key) ? this.data[key] : undefined; }
  set(key, value) {
    if (value === null || value === undefined) delete this.data[key];
    else this.data[key] = value;
    this._save?.(key, value);
  }
  getAsPropertyId(key) {
    const value = this.get(key);
    return typeof value === 'string' && value ? _propertyId(value) : null;
  }
  getOrder() { return Array.isArray(this.data.order) ? this.data.order.filter(p => typeof p === 'string').map(_propertyId) : []; }
  getSort() {
    return (Array.isArray(this.data.sort) ? this.data.sort : [])
      .filter(s => typeof (s?.property ?? s?.column) === 'string')
      .map(s => ({
        property: _propertyId(s.property ?? s.column),
        direction: String(s.direction || 'ASC').toUpperCase() === 'DESC' ? 'DESC' : 'ASC',
      }));
  }
  getLimit() {
    const n = Number(this.data.limit);
    return Number.isFinite(n) && n > 0 ? Math.floor(n) : 0;
  }
  getDisplayName(propertyId) {
    const id = _propertyId(propertyId);
    const { name } = parsePropertyId(id);
    const props = this.query?.properties || {};
    const own = Object.keys(props).find(k => _propertyId(k) === id);
    const label = own && props[own]?.displayName;
    return typeof label === 'string' && label ? label : name;
  }
  // An option that holds a formula, worked out for the file the base is in.
  getEvaluatedFormula(view, key) {
    const text = this.get(key);
    const { run, currentFile } = view?.queryController || {};
    if (typeof text !== 'string' || !text || !run || !currentFile) return NullValue.value;
    try { return run.evaluate(text, new BasesEntry(view.queryController, currentFile)); } catch (_) { return NullValue.value; }
  }
}

class BasesView extends Component {
  constructor(controller) {
    super();
    this.queryController = controller;
    this.app = controller?.app || window.__pluginApp;
    this.config = undefined;
    this.data = undefined;
    this.allProperties = [];
  }
  onDataUpdated() {}
  onResize() {}
  focus() {}
  getViewActions() { return []; }
  getEphemeralState() { return {}; }
  setEphemeralState(_state) {}
  // A new note next to the others, opened. `processFrontmatter` fills in what
  // makes it match the view.
  async createFileForView(baseFileName, processFrontmatter) {
    const { fileManager, workspace } = this.app;
    const folder = fileManager.getNewFileParent(this.queryController?.currentFile?.path || '');
    const file = await fileManager.createNewFile(folder, baseFileName || undefined);
    if (typeof processFrontmatter === 'function') await fileManager.processFrontMatter(file, processFrontmatter);
    await workspace.getLeaf('tab').openFile(file);
  }
}

// One open base, as its view sees it (bases_host.js fills it).
class QueryController extends Component {
  constructor(app) {
    super();
    this.app = app;
    this.query = { views: [], formulas: {}, properties: {} };
    this.viewName = '';
    this.view = null;
    this.currentFile = null;
    this.run = null; // _FormulaRun of the last query
    this.events = new Events();
  }
  selectView(_name) {}
  // TaskNotes wraps this one to draw again after the config changed.
  onConfigChanged() {}
}

Object.assign(window.__obsidianModule, {
  parsePropertyId, BasesEntry, BasesEntryGroup, BasesQueryResult, BasesViewConfig, BasesView, QueryController,
});
