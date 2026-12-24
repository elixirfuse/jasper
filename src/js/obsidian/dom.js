/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/dom.js
   Part of the Obsidian API shim: the DOM helper methods Obsidian installs on
   Node/Element/HTMLElement/DocumentFragment prototypes plus the matching
   globals (createEl, createDiv, createSpan, createSvg, createFragment, fish,
   fishAll, activeDocument, activeWindow, sleep). Nearly every community
   plugin's settings tab starts with `containerEl.empty()` and builds its UI
   with `createEl()`, so without these most plugins throw on first render.

   Scope and safety:
   - Installed LAZILY by plugin_loader.js right before the first community
     plugin is evaluated (`window._installObsidianDomHelpers()`), so a vault
     with no plugins never touches the shared prototypes.
   - Every helper is defined non-enumerable, writable, configurable, and only
     when the name is not already present on that prototype (native or
     another polyfill always wins). `for...in` over elements is unaffected.
   - Text goes through textContent, attributes through setAttribute: nothing
     here parses HTML, so the helpers add no innerHTML sink.
   ═══════════════════════════════════════════════════════ */

'use strict';

let _obsidianDomInstalled = false;

function _defineHelper(proto, name, value) {
  if (!proto || Object.prototype.hasOwnProperty.call(proto, name) || name in proto) return;
  Object.defineProperty(proto, name, { value, writable: true, configurable: true, enumerable: false });
}

function _defineGetter(proto, name, get) {
  if (!proto || name in proto) return;
  Object.defineProperty(proto, name, { get, configurable: true, enumerable: false });
}

// Split Obsidian's class inputs: 'a b', ['a', 'b c'] -> ['a', 'b', 'c'].
function _splitClasses(input) {
  const out = [];
  for (const item of [].concat(input ?? [])) {
    if (item == null) continue;
    for (const c of String(item).split(/\s+/)) if (c) out.push(c);
  }
  return out;
}

// Apply an Obsidian DomElementInfo object (or a bare class string) to `el`.
function _applyElementInfo(el, o) {
  if (o == null) return;
  if (typeof o === 'string') o = { cls: o };
  if (o.cls != null) el.classList.add(..._splitClasses(o.cls));
  if (o.text != null) {
    if (o.text instanceof Node) el.appendChild(o.text);
    else el.textContent = String(o.text);
  }
  if (o.attr) {
    for (const [k, v] of Object.entries(o.attr)) {
      if (v === null || v === undefined || v === false) el.removeAttribute(k);
      else el.setAttribute(k, v === true ? '' : String(v));
    }
  }
  for (const key of ['title', 'href', 'type', 'placeholder']) {
    if (o[key] != null) el.setAttribute(key, String(o[key]));
  }
  if (o.value != null && 'value' in el) el.value = String(o.value);
  if (o.parent) {
    if (o.prepend) o.parent.insertBefore(el, o.parent.firstChild);
    else o.parent.appendChild(el);
  }
}

const _SVG_NS = 'http://www.w3.org/2000/svg';

function _createElGlobal(tag, o, callback) {
  const el = document.createElement(tag);
  _applyElementInfo(el, o);
  if (typeof callback === 'function') callback(el);
  return el;
}

function _createSvgGlobal(tag, o, callback) {
  const el = document.createElementNS(_SVG_NS, tag);
  _applyElementInfo(el, o);
  if (typeof callback === 'function') callback(el);
  return el;
}

// Shared by Node and DocumentFragment: create a child appended to `this`
// unless `o.parent` / `o.prepend` says otherwise.
function _createChild(factory) {
  return function (tag, o, callback) {
    const info = typeof o === 'string' ? { cls: o } : { ...(o || {}) };
    const parent = info.parent || this;
    const prepend = !!info.prepend;
    delete info.parent;
    delete info.prepend;
    const el = factory(tag, info);
    if (prepend) parent.insertBefore(el, parent.firstChild);
    else parent.appendChild(el);
    if (typeof callback === 'function') callback(el);
    return el;
  };
}

// The CodeMirror 5 mode registry, which Obsidian still exposes: plugins define
// stream modes on it and wrap them in CM6's StreamLanguage (Templater).
function _createModeRegistry() {
  const modes = {};
  const mimeModes = {};
  const resolve = spec => {
    const found = typeof spec === 'string' && mimeModes[spec] ? mimeModes[spec] : spec;
    return typeof found === 'string' ? { name: found } : (found || {});
  };
  return {
    modes,
    mimeModes,
    Pass: {},
    defineMode(name, factory) { modes[name] = factory; },
    defineMIME(mime, spec) { mimeModes[mime] = spec; },
    registerHelper() {},
    getMode(config, spec) {
      const info = resolve(spec);
      const factory = modes[info.name];
      if (!factory) return { name: 'null', token: stream => { stream.skipToEnd(); return null; } };
      const mode = factory({ indentUnit: 4, ...config }, info);
      mode.name = info.name;
      return mode;
    },
    startState(mode, a, b) { return mode.startState ? mode.startState(a, b) : true; },
    copyState(mode, state) {
      if (mode.copyState) return mode.copyState(state);
      if (!state || typeof state !== 'object') return state;
      return Object.fromEntries(Object.entries(state)
        .map(([k, v]) => [k, Array.isArray(v) ? [...v] : v]));
    },
  };
}

// ── Electron <webview> ──
// Obsidian desktop is Electron, where `<webview src>` embeds a remote page
// (Smart Connections' StoryModal does). Jasper never renders a remote page in
// the app (docs/SECURITY.md §6), so a plugin's `webview` becomes a placeholder
// whose button hands the address to the OS browser through
// `webviewer_open_external` (Rust: validate_web_url + nav_policy::classify),
// the same command a Live Preview http(s) link uses, and never the in-app
// Web Viewer. The address stays in a closure, never in a `src` attribute, so
// nothing can load it. Plugins still read it back (`getAttribute('src')`).
function _webviewExternalUrl(raw) {
  if (typeof raw !== 'string' || !raw.trim()) return null;
  let url;
  // URL() canonicalises first (strips tab/newline and leading C0/space), so
  // `java\tscript:` reads as javascript: and fails the scheme check below.
  try { url = new URL(raw); } catch (_) { return null; }
  return url.protocol === 'http:' || url.protocol === 'https:' ? url.href : null;
}

function _openWebviewExternally(raw) {
  const url = _webviewExternalUrl(raw);
  if (!url || !window.__TAURI__ || typeof api === 'undefined' ||
    typeof api.webviewerOpenExternal !== 'function') return false;
  api.webviewerOpenExternal(url).catch(err => {
    console.warn('[plugins] webview: open in browser failed', err);
  });
  return true;
}

function _createWebviewPlaceholder(doc, nativeCreate) {
  const t = (key, fallback) =>
    (typeof I18n !== 'undefined' && typeof I18n.t === 'function' ? I18n.t(key) : fallback);
  const el = nativeCreate.call(doc, 'div');
  el.className = 'jasper-webview-placeholder';
  const msg = nativeCreate.call(doc, 'p');
  msg.textContent = t('plugin_webview.blocked',
    'This plugin wants to show a web page here. Jasper does not load web pages inside the app.');
  const btn = nativeCreate.call(doc, 'button');
  btn.type = 'button';
  btn.className = 'mod-cta';
  btn.textContent = t('plugin_webview.open_in_browser', 'Open in browser');
  const note = nativeCreate.call(doc, 'p');
  note.className = 'jasper-webview-note';
  el.append(msg, btn, note);

  let src = null;
  const sync = () => {
    const ok = !!_webviewExternalUrl(src);
    btn.disabled = !ok;
    note.textContent = ok ? '' : t('plugin_webview.unsupported',
      'This address cannot be opened. Only http and https links open in the browser.');
  };
  btn.addEventListener('click', (e) => {
    e.preventDefault();
    e.stopPropagation();
    _openWebviewExternally(src);
  });
  const isSrc = (name) => String(name).toLowerCase() === 'src';
  const ElP = Element.prototype;
  const method = (value) => ({ value, writable: true, configurable: true, enumerable: false });
  Object.defineProperties(el, {
    src: {
      get: () => src ?? '',
      set: (v) => { src = v == null ? null : String(v); sync(); },
      configurable: true,
    },
    setAttribute: method(function (name, value) {
      if (isSrc(name)) { this.src = value; return; }
      ElP.setAttribute.call(this, name, value);
    }),
    getAttribute: method(function (name) {
      return isSrc(name) ? src : ElP.getAttribute.call(this, name);
    }),
    hasAttribute: method(function (name) {
      return isSrc(name) ? src != null : ElP.hasAttribute.call(this, name);
    }),
    removeAttribute: method(function (name) {
      if (isSrc(name)) { src = null; sync(); return; }
      ElP.removeAttribute.call(this, name);
    }),
  });
  sync();
  return el;
}

function _installObsidianDomHelpers() {
  if (_obsidianDomInstalled) return;
  _obsidianDomInstalled = true;

  // `webview` from plugin code (createEl or document.createElement) becomes
  // the placeholder above. Installed with the other helpers, so a vault with
  // no plugins keeps the native createElement.
  const nativeCreateElement = Document.prototype.createElement;
  Object.defineProperty(Document.prototype, 'createElement', {
    value: function createElement(tag, options) {
      if (typeof tag === 'string' && tag.toLowerCase() === 'webview') {
        return _createWebviewPlaceholder(this, nativeCreateElement);
      }
      return nativeCreateElement.call(this, tag, options);
    },
    writable: true, configurable: true, enumerable: false,
  });

  const NodeP = Node.prototype;
  const ElP = Element.prototype;
  const HtmlP = HTMLElement.prototype;
  const FragP = DocumentFragment.prototype;

  const createEl = _createChild(_createElGlobal);
  const createSvg = _createChild(_createSvgGlobal);
  function createDiv(o, cb) { return createEl.call(this, 'div', o, cb); }
  function createSpan(o, cb) { return createEl.call(this, 'span', o, cb); }

  // ── Node ──
  _defineHelper(NodeP, 'empty', function () {
    while (this.firstChild) this.removeChild(this.firstChild);
  });
  _defineHelper(NodeP, 'detach', function () {
    this.parentNode?.removeChild(this);
  });
  _defineHelper(NodeP, 'insertAfter', function (node, child) {
    this.insertBefore(node, child ? child.nextSibling : this.firstChild);
    return node;
  });
  _defineHelper(NodeP, 'indexOf', function (other) {
    return Array.prototype.indexOf.call(this.childNodes, other);
  });
  _defineHelper(NodeP, 'setChildrenInPlace', function (children) {
    const want = new Set(children);
    for (const c of Array.from(this.childNodes)) if (!want.has(c)) this.removeChild(c);
    let ref = this.firstChild;
    for (const c of children) {
      if (c === ref) ref = ref.nextSibling;
      else this.insertBefore(c, ref);
    }
  });
  _defineHelper(NodeP, 'appendText', function (val) {
    this.appendChild(document.createTextNode(String(val)));
  });
  _defineHelper(NodeP, 'createEl', createEl);
  _defineHelper(NodeP, 'createDiv', createDiv);
  _defineHelper(NodeP, 'createSpan', createSpan);
  _defineHelper(NodeP, 'createSvg', createSvg);
  _defineGetter(NodeP, 'doc', function () { return this.ownerDocument || document; });
  _defineGetter(NodeP, 'win', function () { return (this.ownerDocument || document).defaultView || window; });
  _defineHelper(NodeP, 'onNodeInserted', function (callback, once) {
    if (typeof callback !== 'function') return () => {};
    let disconnected = false;
    const fire = () => {
      if (disconnected) return;
      callback();
      if (once) stop();
    };
    let observer = null;
    const stop = () => {
      disconnected = true;
      if (observer) { observer.disconnect(); observer = null; }
    };
    if (this.isConnected) {
      queueMicrotask(fire);
    } else if (typeof MutationObserver === 'function') {
      observer = new MutationObserver(() => {
        if (this.isConnected) fire();
      });
      observer.observe(document.documentElement || document, { childList: true, subtree: true });
    }
    return stop;
  });

  // Obsidian's cross-window `instanceof`. One window here, so plain is right.
  function instanceOf(type) { return this instanceof type; }
  _defineHelper(NodeP, 'instanceOf', instanceOf);
  _defineHelper(UIEvent.prototype, 'instanceOf', instanceOf);
  _defineGetter(UIEvent.prototype, 'targetNode', function () { return this.target instanceof Node ? this.target : null; });
  _defineGetter(UIEvent.prototype, 'win', function () { return this.view || this.targetNode?.win || window; });
  _defineGetter(UIEvent.prototype, 'doc', function () { return this.win.document; });

  // Obsidian moves views between its own windows. Jasper's pop-outs are
  // separate webviews, so a node never migrates: return the unsubscribe only.
  _defineHelper(NodeP, 'onWindowMigrated', function () {
    return () => {};
  });

  // ── DocumentFragment (createFragment(cb) builds into one) ──
  _defineHelper(FragP, 'createEl', createEl);
  _defineHelper(FragP, 'createDiv', createDiv);
  _defineHelper(FragP, 'createSpan', createSpan);
  _defineHelper(FragP, 'createSvg', createSvg);

  // ── Element ──
  _defineHelper(ElP, 'getText', function () { return this.textContent || ''; });
  _defineHelper(ElP, 'setText', function (val) {
    if (val instanceof Node) { this.textContent = ''; this.appendChild(val); }
    else this.textContent = val == null ? '' : String(val);
  });
  _defineHelper(ElP, 'addClass', function (...c) { this.classList.add(..._splitClasses(c)); });
  _defineHelper(ElP, 'addClasses', function (c) { this.classList.add(..._splitClasses(c)); });
  _defineHelper(ElP, 'removeClass', function (...c) { this.classList.remove(..._splitClasses(c)); });
  _defineHelper(ElP, 'removeClasses', function (c) { this.classList.remove(..._splitClasses(c)); });
  _defineHelper(ElP, 'toggleClass', function (c, value) {
    for (const cls of _splitClasses(c)) this.classList.toggle(cls, !!value);
  });
  _defineHelper(ElP, 'hasClass', function (c) { return this.classList.contains(c); });
  _defineHelper(ElP, 'setAttr', function (name, value) {
    if (value === null || value === undefined || value === false) this.removeAttribute(name);
    else this.setAttribute(name, value === true ? '' : String(value));
  });
  _defineHelper(ElP, 'setAttrs', function (obj) {
    for (const [k, v] of Object.entries(obj || {})) this.setAttr(k, v);
  });
  _defineHelper(ElP, 'getAttr', function (name) { return this.getAttribute(name); });
  _defineHelper(ElP, 'matchParent', function (selector, lastParent) {
    let el = this;
    while (el && el !== lastParent) {
      if (el.matches?.(selector)) return el;
      el = el.parentElement;
    }
    return null;
  });
  _defineHelper(ElP, 'find', function (selector) { return this.querySelector(selector); });
  _defineHelper(ElP, 'findAll', function (selector) { return Array.from(this.querySelectorAll(selector)); });
  _defineHelper(ElP, 'findAllSelf', function (selector) {
    const all = Array.from(this.querySelectorAll(selector));
    return this.matches(selector) ? [this, ...all] : all;
  });
  _defineHelper(ElP, 'getCssPropertyValue', function (prop, pseudo) {
    return getComputedStyle(this, pseudo).getPropertyValue(prop);
  });
  _defineHelper(ElP, 'isActiveElement', function () { return this.ownerDocument?.activeElement === this; });

  // ── HTMLElement ──
  // show/hide/toggle use Obsidian's semantics (inline display), not `hidden`.
  _defineHelper(HtmlP, 'show', function () { this.style.display = ''; });
  _defineHelper(HtmlP, 'hide', function () { this.style.display = 'none'; });
  _defineHelper(HtmlP, 'toggle', function (show) { this.style.display = show ? '' : 'none'; });
  _defineHelper(HtmlP, 'toggleVisibility', function (visible) { this.style.visibility = visible ? '' : 'hidden'; });
  _defineHelper(HtmlP, 'isShown', function () { return !!this.offsetParent; });
  _defineHelper(HtmlP, 'setCssStyles', function (styles) { Object.assign(this.style, styles || {}); });
  _defineHelper(HtmlP, 'setCssProps', function (props) {
    for (const [k, v] of Object.entries(props || {})) this.style.setProperty(k, v);
  });
  _defineGetter(HtmlP, 'innerWidth', function () {
    const cs = getComputedStyle(this);
    return this.clientWidth - parseFloat(cs.paddingLeft) - parseFloat(cs.paddingRight);
  });
  _defineGetter(HtmlP, 'innerHeight', function () {
    const cs = getComputedStyle(this);
    return this.clientHeight - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom);
  });
  _defineHelper(HtmlP, 'onClickEvent', function (listener, options) {
    this.addEventListener('click', listener, options);
    this.addEventListener('auxclick', listener, options);
  });
  function _delegatedOn(type, selector, listener, options) {
    const handler = (evt) => {
      const target = evt.target instanceof Element ? evt.target.closest(selector) : null;
      if (target && this.contains(target)) listener.call(this, evt, target);
    };
    const key = '_obsidianDelegates';
    if (!this[key]) Object.defineProperty(this, key, { value: [], configurable: true });
    this[key].push({ type, selector, listener, options, handler });
    this.addEventListener(type, handler, options);
  }
  function _delegatedOff(type, selector, listener, options) {
    const list = this._obsidianDelegates;
    if (!list) return;
    for (let i = list.length - 1; i >= 0; i--) {
      const d = list[i];
      if (d.type === type && d.selector === selector && d.listener === listener) {
        this.removeEventListener(type, d.handler, options ?? d.options);
        list.splice(i, 1);
      }
    }
  }
  // Delegated listeners: el.on('click', '.item', (evt, target) => ...).
  _defineHelper(HtmlP, 'on', _delegatedOn);
  _defineHelper(HtmlP, 'off', _delegatedOff);
  _defineHelper(Document.prototype, 'on', _delegatedOn);
  _defineHelper(Document.prototype, 'off', _delegatedOff);

  _defineHelper(String.prototype, 'contains', function (target) {
    return this.includes(target);
  });
  _defineHelper(Array.prototype, 'contains', function (target) {
    return this.includes(target);
  });
  // Obsidian's other Array extensions. obsidian-kanban calls remove() in
  // onunload, so a missing one leaves the plugin half torn down.
  _defineHelper(Array.prototype, 'remove', function (target) {
    for (let i = this.length - 1; i >= 0; i--) if (this[i] === target) this.splice(i, 1);
  });
  _defineHelper(Array.prototype, 'first', function () { return this[0]; });
  _defineHelper(Array.prototype, 'last', function () { return this[this.length - 1]; });
  _defineHelper(Array.prototype, 'unique', function () { return Array.from(new Set(this)); });

  // ── Globals ──
  const g = window;
  const defineGlobal = (name, value) => { if (!(name in g)) g[name] = value; };
  defineGlobal('createEl', _createElGlobal);
  defineGlobal('createDiv', (o, cb) => _createElGlobal('div', o, cb));
  defineGlobal('createSpan', (o, cb) => _createElGlobal('span', o, cb));
  defineGlobal('createSvg', _createSvgGlobal);
  defineGlobal('createFragment', (cb) => {
    const frag = document.createDocumentFragment();
    if (typeof cb === 'function') cb(frag);
    return frag;
  });
  defineGlobal('fish', (selector) => document.querySelector(selector));
  defineGlobal('fishAll', (selector) => Array.from(document.querySelectorAll(selector)));
  defineGlobal('activeDocument', document);
  defineGlobal('activeWindow', window);
  defineGlobal('sleep', (ms) => new Promise(r => setTimeout(r, ms)));
  defineGlobal('CodeMirror', _createModeRegistry());
  // The same Vim object Jasper's editor runs, so plugin ex-commands and
  // mappings (obsidian-outliner) apply to the live keymap.
  defineGlobal('CodeMirrorAdapter', { commands: {}, Vim: window.JasperEditor?.Vim });
}

window._installObsidianDomHelpers = _installObsidianDomHelpers;
