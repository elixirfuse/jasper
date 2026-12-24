/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/bases_values.js
   Part of the Obsidian API shim: the value classes a Bases view reads from an
   entry (StringValue, DateValue, ListValue...). Plugins look at `.data`,
   `.date`, `.file` and the class name. Loads after obsidian.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Note text becomes text nodes or a DOM built here, never markup.
class Value {
  static type = 'any';
  static equals(a, b) {
    if (a === b) return true;
    return !!a && !!b && a.constructor === b.constructor && a.equals(b);
  }
  static looseEquals(a, b) {
    return Value.equals(a, b) || (!!a && !!b && a.looseEquals(b));
  }
  toString() { return ''; }
  isTruthy() { return false; }
  equals(other) { return this.toString() === other?.toString(); }
  looseEquals(other) { return this.toString() === other?.toString(); }
  renderTo(el, _ctx) { el.appendChild(document.createTextNode(this.toString())); }
}

class NullValue extends Value {
  static type = 'null';
  static value = new NullValue();
  equals(other) { return other instanceof NullValue; }
  looseEquals(other) { return other instanceof NullValue; }
  renderTo() {}
}

class NotNullValue extends Value {
  isTruthy() { return true; }
}

class PrimitiveValue extends NotNullValue {
  constructor(data) {
    super();
    this.data = data;
  }
  toString() { return String(this.data); }
  isTruthy() { return !!this.data; }
  equals(other) { return this.data === other?.data; }
}

class StringValue extends PrimitiveValue { static type = 'String'; }
class NumberValue extends PrimitiveValue { static type = 'Number'; }

class BooleanValue extends PrimitiveValue {
  static type = 'Boolean';
  renderTo(el) {
    const box = document.createElement('input');
    box.type = 'checkbox';
    box.checked = !!this.data;
    box.disabled = true;
    el.appendChild(box);
  }
}

class TagValue extends StringValue {
  static type = 'Tag';
  constructor(tag) {
    const text = String(tag ?? '');
    super(text.startsWith('#') ? text : `#${text}`);
  }
  equals(other) { return this.data.toLowerCase() === String(other?.data).toLowerCase(); }
  renderTo(el, ctx) { _renderTag(this.data, el, ctx?.app); }
}

function _renderTag(tag, el, app) {
  const a = document.createElement('a');
  a.className = 'tag';
  a.textContent = tag;
  a.addEventListener('click', (e) => {
    e.preventDefault();
    e.stopPropagation();
    app?.internalPlugins?.getEnabledPluginById?.('global-search')?.openGlobalSearch?.(`tag:${tag}`);
  });
  el.appendChild(a);
}

// `data` is the link without its brackets, `toString()` the whole link.
class LinkValue extends StringValue {
  static type = 'Link';
  constructor(app, link, sourcePath = '', display = null) {
    super(String(link ?? ''));
    this.app = app;
    this.sourcePath = sourcePath;
    this.display = display;
  }
  static parseFromString(app, input, sourcePath) {
    const found = _wholeLink(String(input ?? '').trim());
    if (!found) return null;
    return new LinkValue(app, found.link, sourcePath || '', found.displayText !== found.link ? new StringValue(found.displayText) : null);
  }
  toString() { return this.display ? `[[${this.data}|${this.display}]]` : `[[${this.data}]]`; }
  equals(other) {
    const file = v => v?.app?.metadataCache?.getFirstLinkpathDest(parseLinktext(v.data).path, v.sourcePath);
    const mine = file(this);
    return this.data === other?.data || (!!mine && mine === file(other));
  }
  renderTo(el, ctx) {
    const app = ctx?.app || this.app;
    const { path } = parseLinktext(this.data);
    const a = document.createElement('a');
    a.className = 'internal-link';
    a.dataset.href = this.data;
    a.textContent = this.display ? String(this.display) : this.data;
    if (path && !app?.metadataCache?.getFirstLinkpathDest(path, this.sourcePath)) a.classList.add('is-unresolved');
    a.addEventListener('click', (e) => {
      e.preventDefault();
      e.stopPropagation();
      app?.workspace?.openLinkText(this.data, this.sourcePath, Keymap.isModEvent(e));
    });
    el.appendChild(a);
  }
}

class UrlValue extends StringValue {
  static type = 'Url';
  constructor(url, display = null) {
    super(String(url ?? ''));
    this.display = display;
  }
  renderTo(el) {
    const text = this.display ? String(this.display) : this.data;
    if (!_opensExternally(this.data)) { el.appendChild(document.createTextNode(text)); return; }
    const a = document.createElement('a');
    a.className = 'external-link';
    a.href = this.data;
    a.rel = 'noopener noreferrer';
    a.textContent = text;
    el.appendChild(a);
  }
}

// Only pictures in the vault: the app loads nothing from the web.
class ImageValue extends StringValue {
  static type = 'Image';
  renderTo(el, ctx) {
    const app = ctx?.app || window.__pluginApp;
    const file = app?.metadataCache?.getFirstLinkpathDest(this.data, '');
    if (!file || !/^(png|jpe?g|gif|webp|bmp|avif|svg)$/i.test(file.extension)) return;
    const img = document.createElement('img');
    img.src = app.vault.getResourcePath(file);
    el.appendChild(img);
  }
}

class IconValue extends StringValue {
  static type = 'Icon';
  renderTo(el) {
    const span = document.createElement('span');
    setIcon(span, this.data);
    el.appendChild(span);
  }
}

class HTMLValue extends StringValue {
  static type = 'HTML';
  renderTo(el) { el.appendChild(sanitizeHTMLToDom(this.data)); }
}

class RegExpValue extends NotNullValue {
  static type = 'RegExp';
  constructor(regexp) {
    super();
    this.regexp = regexp;
  }
  toString() { return String(this.regexp); }
}

class FileValue extends NotNullValue {
  static type = 'File';
  constructor(app, file) {
    super();
    this.app = app;
    this.file = file;
  }
  toString() { return this.file?.path || ''; }
  renderTo(el, ctx) {
    if (!this.file) return;
    new LinkValue(this.app, this.file.path, '', new StringValue(this.file.basename)).renderTo(el, ctx);
  }
}

const _DATE_TEXT = /^\d{4}-\d{2}-\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:\.\d{1,9})?)?(?:Z|[+-]\d{2}:?\d{2})?)?$/;

class DateValue extends NotNullValue {
  static type = 'Date';
  constructor(date, time = false) {
    super();
    this.date = date;
    this.time = time;
  }
  // A date without a time is that day here, not in UTC.
  static parseFromString(input) {
    const text = String(input ?? '').trim();
    if (!_DATE_TEXT.test(text)) return null;
    const time = text.length > 10;
    const date = new Date(time ? text.replace(' ', 'T') : `${text}T00:00:00`);
    return Number.isNaN(date.getTime()) ? null : new DateValue(date, time);
  }
  toString() { return window.moment(this.date).format(this.time ? 'YYYY-MM-DD HH:mm:ss' : 'YYYY-MM-DD'); }
  dateOnly() {
    const day = new Date(this.date);
    day.setHours(0, 0, 0, 0);
    return new DateValue(day, false);
  }
  relative() { return window.moment(this.date).fromNow(); }
  equals(other) { return this.date.getTime() === other?.date?.getTime(); }
}

class RelativeDateValue extends DateValue {
  toString() { return this.relative(); }
}

class DurationValue extends NotNullValue {
  static type = 'Duration';
  constructor(years = 0, months = 0, days = 0, hours = 0, minutes = 0, seconds = 0, milliseconds = 0) {
    super();
    Object.assign(this, { years, months, days, hours, minutes, seconds, milliseconds });
  }
  static _of(d) {
    return new DurationValue(d.years(), d.months(), d.days(), d.hours(), d.minutes(), d.seconds(), d.milliseconds());
  }
  static parseFromString(input) {
    const text = String(input ?? '').trim();
    if (!/^[+-]?P(?=.)[\d.,YMWDTHS+-]*$/.test(text)) return null;
    return DurationValue._of(window.moment.duration(text));
  }
  static fromMilliseconds(ms) { return DurationValue._of(window.moment.duration(ms)); }
  _duration() {
    const { years, months, days, hours, minutes, seconds, milliseconds } = this;
    return window.moment.duration({ years, months, days, hours, minutes, seconds, milliseconds });
  }
  getMilliseconds() { return this._duration().asMilliseconds(); }
  addToDate(value, subtract) {
    const m = window.moment(value.date);
    return new DateValue(m[subtract ? 'subtract' : 'add'](this._duration()).toDate(), value.time);
  }
  isTruthy() { return this.getMilliseconds() !== 0; }
  toString() { return this._duration().humanize(); }
}

// `data` holds the raw values; get() wraps the one asked for.
class ListValue extends NotNullValue {
  static type = 'List';
  constructor(values, wrap = _toValue) {
    super();
    this.data = values;
    this._wrap = wrap;
  }
  length() { return this.data.length; }
  get(index) {
    const v = this.data[index];
    return v instanceof Value ? v : this._wrap(v);
  }
  _values() { return this.data.map((_, i) => this.get(i)); }
  includes(value) { return this._values().some(v => Value.looseEquals(v, value)); }
  concat(other) { return new ListValue([...this._values(), ...(other instanceof ListValue ? other._values() : [other])]); }
  isTruthy() { return this.data.length > 0; }
  toString() { return this._values().map(String).join(', '); }
  equals(other) {
    return this.data.length === other?.data?.length && this._values().every((v, i) => Value.equals(v, other.get(i)));
  }
  renderTo(el, ctx) {
    const list = el.appendChild(document.createElement('span'));
    list.className = 'value-list-container';
    this._values().forEach((v, i) => {
      if (i) list.appendChild(document.createTextNode(', '));
      const item = list.appendChild(document.createElement('span'));
      item.className = 'value-list-element';
      v.renderTo(item, ctx);
    });
  }
}

class ObjectValue extends NotNullValue {
  static type = 'Object';
  constructor(data, wrap = _toValue) {
    super();
    this.data = data;
    this._wrap = wrap;
  }
  get(key) {
    if (!Object.hasOwn(this.data, key)) return NullValue.value;
    const v = this.data[key];
    return v instanceof Value ? v : this._wrap(v);
  }
  isEmpty() { return Object.keys(this.data).length === 0; }
  isTruthy() { return !this.isEmpty(); }
  toString() {
    try { return JSON.stringify(this.data) ?? ''; } catch (_) { return ''; }
  }
}

// What a property holds, as Obsidian reads it: a whole link and a date are
// recognized in text.
function _toValue(raw, app = window.__pluginApp, sourcePath = '') {
  if (raw === null || raw === undefined || typeof raw === 'function') return NullValue.value;
  if (raw instanceof Value) return raw;
  if (typeof raw === 'string') {
    return LinkValue.parseFromString(app, raw, sourcePath) || DateValue.parseFromString(raw) || new StringValue(raw);
  }
  if (typeof raw === 'number') return new NumberValue(raw);
  if (typeof raw === 'boolean') return new BooleanValue(raw);
  if (raw instanceof Date) return new DateValue(new Date(raw), true);
  const wrap = v => _toValue(v, app, sourcePath);
  if (Array.isArray(raw)) return new ListValue(raw.slice(), wrap);
  return new ObjectValue({ ...raw }, wrap);
}

// Order for sorting: numbers and dates by value, the rest as text.
// A missing value is handled by the callers: it goes last either way.
function _compareValues(a, b) {
  const num = v => (v instanceof NumberValue ? v.data : v instanceof DateValue ? v.date.getTime()
    : v instanceof DurationValue ? v.getMilliseconds() : v instanceof BooleanValue ? Number(v.data) : null);
  const x = num(a);
  const y = num(b);
  if (x !== null && y !== null) return x - y;
  return String(a).localeCompare(String(b), undefined, { numeric: true, sensitivity: 'base' });
}

// Where a value is drawn; plugins hand it to renderTo() (app.renderContext).
class RenderContext {
  constructor(app) {
    this.app = app || null;
    this.hoverPopover = null;
  }
}

Object.defineProperty(App.prototype, 'renderContext', {
  configurable: true,
  get() { return (this._renderContext ||= new RenderContext(this)); },
});

Object.assign(window.__obsidianModule, {
  Value, NotNullValue, NullValue, PrimitiveValue, StringValue, NumberValue, BooleanValue, TagValue, LinkValue, UrlValue,
  ImageValue, IconValue, HTMLValue, RegExpValue, FileValue, DateValue, RelativeDateValue, DurationValue, ListValue,
  ObjectValue, RenderContext,
});
