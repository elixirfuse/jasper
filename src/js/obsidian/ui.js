/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/ui.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── UI components ──────────────────────────────────────────────────────

class Modal {
  constructor(app) {
    this.app = app;
    this.scope = typeof Scope === 'function' ? new Scope() : null;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'modal-container plugin-modal';
    this.modalEl = document.createElement('div');
    this.modalEl.className = 'modal';
    this.titleEl = document.createElement('div');
    this.titleEl.className = 'modal-title';
    this.contentEl = document.createElement('div');
    this.contentEl.className = 'modal-content';
    this.modalEl.appendChild(this.titleEl);
    this.modalEl.appendChild(this.contentEl);
    this.containerEl.appendChild(this.modalEl);
    this.shouldRestoreSelection = false;
  }
  open() {
    document.body.appendChild(this.containerEl);
    this.onOpen();
  }
  close() {
    this.containerEl.remove();
    this.onClose();
  }
  onOpen() {}
  onClose() {}
}

class FuzzySuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
  }
  getItems() { return []; }
  getItemText(item) { return item; }
  onChooseItem(item) {}
}

class SuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
  }
  getSuggestions(query) { return []; }
  renderSuggestion(value, el) { el.textContent = value; }
  onChooseSuggestion(item) {}
}

class Menu {
  constructor() {
    this._items = [];
  }
  addItem(cb) {
    const item = {
      setTitle(title) { this.title = title; return this; },
      setIcon(icon) { this.icon = icon; return this; },
      setActive(active) { this.active = active; return this; },
      setChecked(checked) { this.checked = checked; return this; },
      setDisabled(disabled) { this.disabled = disabled; return this; },
      setSection(section) { this.section = section; return this; },
      onClick(callback) { this.onClick = callback; return this; },
      setSubmenu() { return this; },
    };
    cb(item);
    this._items.push(item);
    return this;
  }
  addSeparator() { this._items.push({ isSeparator: true }); return this; }
  showAtPosition(pos) {
    // Stub: real impl creates a context menu div. For now, log.
    console.log('[menu]', this._items);
  }
  showAtMouseEvent(evt) { this.showAtPosition({ x: evt.clientX, y: evt.clientY }); }
  hide() {}
}

// ── Type stubs ─────────────────────────────────────────────────────────

class Pos {
  constructor(line, ch) { this.line = line || 0; this.ch = ch || 0; }
}

const Loc = { line: 0, col: 0, offset: 0 };

// ── Icon utilities ─────────────────────────────────────────────────────

// Null prototype: plugin-supplied ids like `constructor`/`toString` must not
// hit Object.prototype members.
const _iconRegistry = Object.create(null);

function addIcon(iconId, svgContent) {
  _iconRegistry[iconId] = svgContent;
}

function getIcon(iconId) {
  return typeof _iconRegistry[iconId] === 'string' ? _iconRegistry[iconId] : '';
}

function setIcon(parentEl, iconId) {
  if (!parentEl) return;
  const svg = _iconRegistry[iconId];
  if (typeof svg !== 'string' || !svg) { parentEl.empty?.(); return; }
  // Plugin-registered SVG is untrusted markup at an innerHTML sink (§8
  // defense-in-depth). DOMPurify's SVG profile keeps <svg>/<path> but strips
  // <script>, on* handlers, <foreignObject>. Sanitize at the sink, not at
  // addIcon store time — never trust a cached, pre-sanitized string. If
  // DOMPurify is missing (degraded serve, stripped vendor dir), drop the icon
  // rather than inject raw markup.
  if (typeof DOMPurify !== 'undefined' && DOMPurify && DOMPurify.sanitize) {
    parentEl.innerHTML = DOMPurify.sanitize(svg, {
      USE_PROFILES: { svg: true, svgFilters: true },
    });
  } else {
    parentEl.empty?.();
  }
}
