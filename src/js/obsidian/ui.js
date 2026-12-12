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
  setTitle(title) {
    this.titleEl.textContent = String(title ?? '');
    return this;
  }
  setContent(content) {
    this.contentEl.innerHTML = '';
    if (content instanceof Node) {
      this.contentEl.appendChild(content);
    } else if (content != null) {
      this.contentEl.textContent = String(content);
    }
    return this;
  }
}

class ConfirmationButton {
  constructor(containerEl, onConfirmClose) {
    this.buttonEl = document.createElement('button');
    this.buttonEl.type = 'button';
    this.buttonEl.className = 'settings-btn';
    this.disabled = false;
    this.isCancel = false;
    this.isInitialFocus = false;
    this._onClick = null;
    this._onConfirmClose = onConfirmClose;
    this.buttonEl.addEventListener('click', (evt) => {
      if (this.disabled) return;
      if (typeof this._onClick === 'function') this._onClick(evt);
      if (!evt?.defaultPrevented && typeof this._onConfirmClose === 'function') {
        this._onConfirmClose();
      }
    });
    if (containerEl) containerEl.appendChild(this.buttonEl);
  }
  static create(containerEl, onClose) {
    return new ConfirmationButton(containerEl, onClose);
  }
  setButtonText(text) {
    this.buttonEl.textContent = String(text ?? '');
    return this;
  }
  setCta() {
    this.buttonEl.classList.add('primary', 'mod-cta');
    return this;
  }
  setWarning() {
    this.buttonEl.classList.add('mod-warning');
    this.buttonEl.style.color = 'var(--warning)';
    return this;
  }
  setCancel() {
    this.isCancel = true;
    this.buttonEl.classList.add('mod-cancel');
    return this;
  }
  setInitialFocus() {
    this.isInitialFocus = true;
    return this;
  }
  setDisabled(disabled) {
    this.disabled = !!disabled;
    this.buttonEl.disabled = this.disabled;
    return this;
  }
  onClick(cb) {
    this._onClick = cb;
    return this;
  }
  then(cb) {
    if (typeof cb === 'function') cb(this);
    return this;
  }
}

class ConfirmationModal extends Modal {
  constructor(app) {
    super(app);
    this.buttons = [];
    this.containerEl.classList.add('mod-confirmation');
    this.buttonContainerEl = document.createElement('div');
    this.buttonContainerEl.className = 'modal-button-container';
    this.modalEl.appendChild(this.buttonContainerEl);
  }
  addClass(cls) {
    if (cls) this.modalEl.classList.add(cls);
    return this;
  }
  addCheckbox(labelText, onChange) {
    const label = document.createElement('label');
    label.className = 'mod-checkbox';
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.tabIndex = -1;
    input.addEventListener('change', () => {
      if (typeof onChange === 'function') onChange(input.checked);
    });
    label.appendChild(input);
    label.appendChild(document.createTextNode(String(labelText ?? '')));
    this.buttonContainerEl.appendChild(label);
    return this;
  }
  addButton(cb) {
    const btn = ConfirmationButton.create(this.buttonContainerEl, () => this.close());
    this.buttons.push(btn);
    if (typeof cb === 'function') cb(btn);
    return this;
  }
  addCancelButton(text) {
    return this.addButton((btn) => btn.setButtonText(text ?? 'Cancel').setCancel());
  }
  open() {
    super.open();
    const initial = this.buttons.find((b) => b.isInitialFocus);
    if (initial && typeof initial.buttonEl?.focus === 'function') {
      initial.buttonEl.focus({ preventScroll: true });
    }
  }
}

class FuzzySuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
    this.inputEl = _createPromptInput();
    this.modalEl.insertBefore(this.inputEl, this.contentEl);
  }
  getItems() { return []; }
  getItemText(item) { return item; }
  onChooseItem(item) {}
}

class SuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 20;
    this.inputEl = _createPromptInput();
    this.modalEl.insertBefore(this.inputEl, this.contentEl);
  }
  getSuggestions(query) { return []; }
  renderSuggestion(value, el) { el.textContent = value; }
  onChooseSuggestion(item) {}
}

function _createPromptInput() {
  const input = document.createElement('input');
  input.type = 'text';
  input.className = 'prompt-input';
  input.setAttribute('autocorrect', 'off');
  input.setAttribute('autocapitalize', 'off');
  input.setAttribute('spellcheck', 'false');
  return input;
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
    if (typeof showContextMenu === 'function') {
      const mapped = this._items.map(item => {
        if (item.isSeparator) return null;
        return {
          label: String(item.title ?? ''),
          disabled: !!item.disabled,
          action: () => {
            if (typeof item.onClick === 'function') item.onClick();
          },
        };
      });
      showContextMenu((pos && pos.x) || 0, (pos && pos.y) || 0, mapped);
      return;
    }
    console.log('[menu]', this._items);
  }
  showAtMouseEvent(evt) { this.showAtPosition({ x: evt.clientX, y: evt.clientY }); }
  hide() {
    if (typeof hideContextMenu === 'function') hideContextMenu();
  }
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
