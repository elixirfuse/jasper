/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/ui.js
   Part of the Obsidian API shim: Modal, ConfirmationModal, SuggestModal,
   FuzzySuggestModal, Menu, Pos/Loc, and Lucide/custom icon registry.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Modals ─────────────────────────────────────────────────────────────

function _createModalCloseIcon() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('viewBox', '0 0 24 24');
  for (const [x1, y1, x2, y2] of [['18', '6', '6', '18'], ['6', '6', '18', '18']]) {
    const line = document.createElementNS(ns, 'line');
    line.setAttribute('x1', x1);
    line.setAttribute('y1', y1);
    line.setAttribute('x2', x2);
    line.setAttribute('y2', y2);
    svg.appendChild(line);
  }
  return svg;
}

class Modal {
  constructor(app) {
    this.app = app;
    this.scope = typeof Scope === 'function' ? new Scope() : null;
    this.containerEl = document.createElement('div');
    this.containerEl.className = 'modal-container plugin-modal';
    this.modalEl = document.createElement('div');
    this.modalEl.className = 'modal';
    this.modalEl.setAttribute('role', 'dialog');
    this.modalEl.setAttribute('aria-modal', 'true');
    this.closeButtonEl = document.createElement('button');
    this.closeButtonEl.type = 'button';
    this.closeButtonEl.className = 'modal-close-button';
    this.closeButtonEl.setAttribute('aria-label', 'Close');
    this.closeButtonEl.title = 'Close';
    this.closeButtonEl.appendChild(_createModalCloseIcon());
    this.closeButtonEl.addEventListener('click', () => this.close());
    this.titleEl = document.createElement('div');
    this.titleEl.className = 'modal-title';
    this.contentEl = document.createElement('div');
    this.contentEl.className = 'modal-content';
    this.modalEl.appendChild(this.closeButtonEl);
    this.modalEl.appendChild(this.titleEl);
    this.modalEl.appendChild(this.contentEl);
    this.containerEl.appendChild(this.modalEl);
    this.shouldRestoreSelection = false;
    this._isOpen = false;
    this._onBackdropClick = (e) => { if (e.target === this.containerEl) this.close(); };
    this._onEscKey = (e) => {
      if (e.key !== 'Escape') return;
      const modals = document.querySelectorAll('.modal-container.plugin-modal');
      if (modals[modals.length - 1] !== this.containerEl) return;
      e.preventDefault();
      e.stopPropagation();
      this.close();
    };
  }
  open() {
    this._isOpen = true;
    document.body.appendChild(this.containerEl);
    this.containerEl.addEventListener('mousedown', this._onBackdropClick);
    document.addEventListener('keydown', this._onEscKey, true);
    this.onOpen();
  }
  close() {
    if (!this._isOpen) return;
    this._isOpen = false;
    this.containerEl.removeEventListener('mousedown', this._onBackdropClick);
    document.removeEventListener('keydown', this._onEscKey, true);
    this.containerEl.remove();
    // Obsidian runs onClose() and THEN the setCloseCallback callback (its
    // close() does `onClose(), onCloseCallback?.call(this)`). The callback is
    // additive: skipping onClose would drop the modal's own cleanup.
    this.onClose();
    if (this._closeCallback) this._closeCallback.call(this);
  }
  setCloseCallback(callback) {
    if (typeof callback === 'function') this._closeCallback = callback;
    return this;
  }
  onOpen() {}
  onClose() {}
  setTitle(title) {
    const text = String(title ?? '');
    this.titleEl.textContent = text;
    if (text) this.modalEl.setAttribute('aria-label', text);
    else this.modalEl.removeAttribute('aria-label');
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
  setButtonText(text) { this.buttonEl.textContent = String(text ?? ''); return this; }
  setCta() { this.buttonEl.classList.add('primary', 'mod-cta'); return this; }
  setWarning() {
    this.buttonEl.classList.add('mod-warning');
    this.buttonEl.style.color = 'var(--warning)';
    return this;
  }
  setCancel() { this.isCancel = true; this.buttonEl.classList.add('mod-cancel'); return this; }
  setInitialFocus() { this.isInitialFocus = true; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.buttonEl.disabled = this.disabled; return this; }
  onClick(cb) { this._onClick = cb; return this; }
  then(cb) { if (typeof cb === 'function') cb(this); return this; }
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
  addClass(cls) { if (cls) this.modalEl.classList.add(cls); return this; }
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

function _createPromptInput() {
  const input = document.createElement('input');
  input.type = 'text';
  input.className = 'prompt-input';
  input.setAttribute('autocorrect', 'off');
  input.setAttribute('autocapitalize', 'off');
  input.setAttribute('spellcheck', 'false');
  return input;
}

class SuggestModal extends Modal {
  constructor(app) {
    super(app);
    this.limit = 100;
    this.emptyStateText = 'No results found';
    this.modalEl.classList.add('prompt');
    this.inputEl = _createPromptInput();
    this.resultContainerEl = document.createElement('div');
    this.resultContainerEl.className = 'prompt-results';
    this.instructionsEl = document.createElement('div');
    this.instructionsEl.className = 'prompt-instructions';
    this.modalEl.insertBefore(this.inputEl, this.contentEl);
    this.modalEl.insertBefore(this.resultContainerEl, this.contentEl);
    this.modalEl.appendChild(this.instructionsEl);
    this._suggestions = [];
    this._selectedIdx = 0;
    this._querySeq = 0;
    this.inputEl.addEventListener('input', () => this._updateSuggestions());
    this.inputEl.addEventListener('keydown', (e) => this._handleKeydown(e));
  }
  setPlaceholder(placeholder) {
    this.inputEl.placeholder = String(placeholder ?? '');
    return this;
  }
  setInstructions(instructions) {
    this.instructionsEl.innerHTML = '';
    if (!Array.isArray(instructions)) return this;
    for (const inst of instructions) {
      const row = document.createElement('div');
      row.className = 'prompt-instruction';
      const cmd = document.createElement('span');
      cmd.className = 'prompt-instruction-command';
      cmd.textContent = inst?.command || '';
      const purpose = document.createElement('span');
      purpose.textContent = inst?.purpose || '';
      row.appendChild(cmd);
      row.appendChild(purpose);
      this.instructionsEl.appendChild(row);
    }
    return this;
  }
  onOpen() {
    this.inputEl.value = '';
    this._updateSuggestions();
    setTimeout(() => this.inputEl.focus(), 0);
  }
  async _updateSuggestions() {
    const seq = ++this._querySeq;
    const query = this.inputEl.value || '';
    let list = [];
    try {
      const res = this.getSuggestions(query);
      list = res && typeof res.then === 'function' ? await res : res;
    } catch (err) {
      console.warn('[plugins] SuggestModal.getSuggestions threw', err);
      list = [];
    }
    if (seq !== this._querySeq) return;
    this._suggestions = Array.isArray(list) ? list.slice(0, this.limit > 0 ? this.limit : list.length) : [];
    this._selectedIdx = 0;
    this._renderList();
  }
  _renderList() {
    this.resultContainerEl.innerHTML = '';
    if (!this._suggestions.length) {
      this.onNoSuggestion();
      return;
    }
    this._suggestions.forEach((item, idx) => {
      const row = document.createElement('div');
      row.className = 'suggestion-item' + (idx === this._selectedIdx ? ' is-selected' : '');
      row.addEventListener('mouseenter', () => { this._setSelected(idx); });
      row.addEventListener('click', (e) => { this.selectSuggestion(item, e); });
      this.renderSuggestion(item, row);
      this.resultContainerEl.appendChild(row);
    });
  }
  onNoSuggestion() {
    this.resultContainerEl.innerHTML = '';
    const empty = document.createElement('div');
    empty.className = 'suggestion-empty';
    empty.textContent = this.emptyStateText;
    this.resultContainerEl.appendChild(empty);
  }
  _setSelected(idx) {
    if (!this._suggestions.length) return;
    this._selectedIdx = Math.max(0, Math.min(idx, this._suggestions.length - 1));
    const rows = this.resultContainerEl.querySelectorAll('.suggestion-item');
    rows.forEach((r, i) => r.classList.toggle('is-selected', i === this._selectedIdx));
    rows[this._selectedIdx]?.scrollIntoView?.({ block: 'nearest' });
  }
  _handleKeydown(e) {
    if (e.isComposing || e.keyCode === 229) return; // as in PopoverSuggest._handleKey
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (this._suggestions.length) this._setSelected((this._selectedIdx + 1) % this._suggestions.length);
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (this._suggestions.length) this._setSelected((this._selectedIdx - 1 + this._suggestions.length) % this._suggestions.length);
    } else if (e.key === 'Enter') {
      if (this._suggestions[this._selectedIdx] !== undefined) e.preventDefault();
      this.selectActiveSuggestion(e);
    }
  }
  selectActiveSuggestion(evt) {
    const chosen = this._suggestions[this._selectedIdx];
    if (chosen !== undefined) this.selectSuggestion(chosen, evt);
  }
  selectSuggestion(value, evt) {
    this.close();
    this.onChooseSuggestion(value, evt);
  }
  getSuggestions(_query) { return []; }
  renderSuggestion(value, el) { el.textContent = String(value ?? ''); }
  onChooseSuggestion(_item, _evt) {}
}

class FuzzySuggestModal extends SuggestModal {
  getSuggestions(query) {
    const items = this.getItems() || [];
    const q = String(query ?? '');
    if (!q.trim()) {
      return items.map(item => ({ item, match: { score: 0, matches: [] } }));
    }
    const search = prepareFuzzySearch(q);
    const out = [];
    for (const item of items) {
      const text = String(this.getItemText(item) ?? '');
      const match = search(text);
      if (match) out.push({ item, match });
    }
    out.sort((a, b) => (b.match.score || 0) - (a.match.score || 0));
    return out;
  }
  renderSuggestion(match, el) {
    const text = String(this.getItemText(match.item) ?? '');
    if (typeof renderMatches === 'function') renderMatches(el, text, match.match?.matches || []);
    else el.textContent = text;
  }
  onChooseSuggestion(match, evt) {
    this.onChooseItem(match.item, evt);
  }
  getItems() { return []; }
  getItemText(item) { return String(item ?? ''); }
  onChooseItem(_item, _evt) {}
}

// ── Menu & MenuItem ────────────────────────────────────────────────────

class MenuItem {
  constructor() {
    this.title = '';
    this.icon = '';
    this.active = false;
    this.checked = false;
    this.disabled = false;
    this.isWarning = false;
    this.isLabel = false;
    this.section = '';
    this._onClick = null;
    this._submenu = null;
  }
  setTitle(title) { this.title = title; return this; }
  setIcon(icon) { this.icon = icon; return this; }
  setActive(active) { this.active = !!active; return this; }
  setChecked(checked) { this.checked = !!checked; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; return this; }
  setSection(section) { this.section = section; return this; }
  setIsLabel(isLabel) { this.isLabel = !!isLabel; return this; }
  setWarning(isWarning) { this.isWarning = !!isWarning; return this; }
  onClick(callback) { this._onClick = callback; return this; }
  // setTitle also takes a DocumentFragment. Text only: both menus show labels.
  _titleText() {
    return this.title instanceof Node ? this.title.textContent : String(this.title ?? '');
  }
  // Obsidian takes no argument and returns the submenu to fill. With a
  // callback the item is returned, for chaining.
  setSubmenu(cb) {
    this._submenu ||= new Menu();
    if (typeof cb !== 'function') return this._submenu;
    cb(this._submenu);
    return this;
  }
}

// A Component, as in Obsidian: loaded while it is on screen, so what a plugin
// registers on it goes away with it.
class Menu extends (typeof Component === 'function' ? Component : class { load() {} unload() {} }) {
  constructor() {
    super();
    this._items = [];
    this._domEl = null;
    this._cleanup = null;
    this._hideCallbacks = [];
    // Jasper renders DOM menus only; the flag is accepted for API parity so
    // plugins calling setUseNativeMenu(false) after a native-menu attempt
    // don't crash. (Obsidian honors it by rendering an Electron menu.)
    this._useNativeMenu = false;
    this._noIcon = false;
    this._shown = false;
    this._sections = [];
  }
  // The order of the named sections ('' is the items that name none). Items of
  // a section that was never listed come after the listed ones.
  addSections(sections) {
    for (const s of Array.isArray(sections) ? sections : []) {
      if (!this._sections.includes(s)) this._sections.push(s);
    }
    return this;
  }
  // Only a menu that asked for sections is sorted: the separators a plugin
  // placed by hand belong between the items around them.
  _orderedItems() {
    if (!this._sections.length) return this._items;
    const groups = new Map(this._sections.map(s => [s, []]));
    for (const item of this._items) {
      const key = item.isSeparator ? '' : (item.section || '');
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(item);
    }
    const filled = [...groups.values()].filter(items => items.some(i => !i.isSeparator));
    return filled.flatMap((items, i) => (i ? [{ isSeparator: true }, ...items] : items));
  }
  addItem(cb) {
    const item = new MenuItem();
    if (typeof cb === 'function') cb(item);
    this._items.push(item);
    return this;
  }
  addSeparator() {
    this._items.push({ isSeparator: true });
    return this;
  }
  // Jasper's menus are one level deep: a submenu's entries follow their
  // parent, which becomes a heading.
  _flatItems() {
    return this._orderedItems().flatMap(item => (item._submenu?._items.length
      ? [Object.assign(item, { isLabel: true }), ...item._submenu._flatItems()]
      : [item]));
  }
  _toContextMenuItems() {
    return this._flatItems().map(item => {
      if (item.isSeparator) return null;
      return {
        label: item._titleText(),
        checked: !!item.checked,
        disabled: !!(item.disabled || item.isLabel),
        danger: !!item.isWarning,
        action: () => {
          if (typeof item._onClick === 'function') item._onClick(new MouseEvent('click'));
        },
      };
    });
  }
  showAtPosition(pos) {
    const x = (pos && pos.x) || 0;
    const y = (pos && pos.y) || 0;
    if (typeof showContextMenu === 'function' && document.getElementById('context-menu')) {
      // The host menu dismisses itself (item click, outside click) without
      // going through Menu.hide(), so it reports back through onHide.
      // _shown is set AFTER the call: showContextMenu first reports the menu
      // it replaces as hidden, which may be this one being re-shown.
      showContextMenu(x, y, this._toContextMenuItems(), { onHide: () => this._fireHide() });
      this._shown = true;
      this.load();
      return this;
    }
    // Re-show: drop the previous DOM without reporting a hide. (Calling
    // hide() here fired onHide at SHOW time.)
    this._teardownDom();
    this._shown = true;
    this.load();
    const menu = document.createElement('div');
    menu.className = 'menu plugin-menu context-menu';
    menu.style.left = `${x}px`;
    menu.style.top = `${y}px`;
    for (const item of this._flatItems()) {
      if (item.isSeparator) {
        const sep = document.createElement('div');
        sep.className = 'menu-separator context-menu-separator';
        menu.appendChild(sep);
        continue;
      }
      const el = document.createElement('div');
      el.className = 'menu-item context-menu-item'
        + (item.disabled ? ' is-disabled disabled' : '')
        + (item.isWarning ? ' is-warning danger' : '')
        + (item.checked ? ' is-checked' : '');
      if (item.icon && !this._noIcon) {
        const iconSpan = document.createElement('span');
        iconSpan.className = 'menu-item-icon';
        setIcon(iconSpan, item.icon);
        el.appendChild(iconSpan);
      }
      const titleSpan = document.createElement('span');
      titleSpan.className = 'menu-item-title';
      titleSpan.textContent = item._titleText();
      el.appendChild(titleSpan);
      if (!item.disabled && !item.isLabel) {
        el.addEventListener('click', (evt) => {
          this.hide();
          if (typeof item._onClick === 'function') item._onClick(evt);
        });
      }
      menu.appendChild(el);
    }
    document.body.appendChild(menu);
    this._domEl = menu;
    const onDown = (e) => { if (!menu.contains(e.target)) this.hide(); };
    const onKey = (e) => { if (e.key === 'Escape') this.hide(); };
    setTimeout(() => {
      document.addEventListener('mousedown', onDown);
      document.addEventListener('keydown', onKey);
    }, 0);
    this._cleanup = () => {
      document.removeEventListener('mousedown', onDown);
      document.removeEventListener('keydown', onKey);
    };
    return this;
  }
  showAtMouseEvent(evt) {
    return this.showAtPosition({ x: evt?.clientX || 0, y: evt?.clientY || 0 });
  }
  // Documented factory, mirroring Obsidian's: suppress the native menu, hand
  // every caller on the SAME event the same Menu (two plugins extending one
  // right-click fill one menu, not two), and show it on the next tick, after
  // the callers have added their items.
  static forEvent(evt) {
    try { evt?.preventDefault?.(); } catch (_) { /* synthetic event */ }
    const known = evt && typeof evt === 'object' ? _menusByEvent.get(evt) : null;
    if (known) return known;
    const menu = new Menu();
    if (evt && typeof evt === 'object') _menusByEvent.set(evt, menu);
    setTimeout(() => menu.showAtMouseEvent(evt), 0);
    return menu;
  }
  setNoIcon() {
    this._noIcon = true;
    return this;
  }
  setUseNativeMenu(useNativeMenu) {
    this._useNativeMenu = !!useNativeMenu;
    return this;
  }
  onHide(callback) {
    if (typeof callback === 'function') this._hideCallbacks.push(callback);
  }
  _teardownDom() {
    if (this._cleanup) { this._cleanup(); this._cleanup = null; }
    if (this._domEl) { this._domEl.remove(); this._domEl = null; }
  }
  hide() {
    this._teardownDom();
    // A never-shown menu must not close the host menu someone else has open.
    if (this._shown && typeof hideContextMenu === 'function') hideContextMenu();
    this._fireHide();
    return this;
  }
  close() { this.hide(); }
  // onHide fires once per shown menu, whichever side closed it: Menu.hide(),
  // or the host context menu dismissing itself. Redundant calls are no-ops.
  _fireHide() {
    if (!this._shown) return;
    this._shown = false;
    this.unload();
    for (const cb of this._hideCallbacks) {
      try { cb(); } catch (err) { console.error('[obsidian] Menu.onHide callback failed:', err); }
    }
  }
}

// One Menu per pointer event (see Menu.forEvent). Weak so events are collected.
const _menusByEvent = new WeakMap();

// ── Types & Icons ──────────────────────────────────────────────────────

class Pos {
  constructor(line, ch) { this.line = line || 0; this.ch = ch || 0; }
}

const Loc = { line: 0, col: 0, offset: 0 };

// Null prototype: plugin-supplied ids like `constructor`/`toString` must not
// hit Object.prototype members.
const _iconRegistry = Object.create(null);

function addIcon(iconId, svgContent) {
  _iconRegistry[iconId] = svgContent;
}

function removeIcon(iconId) {
  delete _iconRegistry[iconId];
}

// Icon ids from before Obsidian moved to Lucide; plugins still pass them.
const _LEGACY_ICONS = {
  'dice': 'dices', 'document': 'file', 'documents': 'files',
  'paste': 'clipboard-paste', 'calendar-with-checkmark': 'calendar-check', 'checkmark': 'check',
  'check-in-circle': 'check-circle-2', 'check-small': 'check', 'cross-in-box': 'x-square',
  'gear': 'settings', 'go-to-file': 'file-input', 'note-glyph': 'file',
  'magnifying-glass': 'search', 'bullet-list': 'list', 'number-list-glyph': 'list-ordered',
  'checkbox-glyph': 'check-square', 'code-glyph': 'code', 'quote-glyph': 'quote',
  'link-glyph': 'link', 'image-glyph': 'image', 'bold-glyph': 'bold',
  'italic-glyph': 'italic', 'strikethrough-glyph': 'strikethrough', 'heading-glyph': 'heading',
  'help': 'help-circle', 'switch': 'repeat', 'popup-open': 'external-link',
  'open-vault': 'vault', 'vertical-split': 'separator-vertical', 'horizontal-split': 'separator-horizontal',
  'left-arrow': 'arrow-left', 'right-arrow': 'arrow-right', 'up-chevron-glyph': 'chevron-up',
  'down-chevron-glyph': 'chevron-down', 'left-arrow-with-tail': 'arrow-left', 'right-arrow-with-tail': 'arrow-right',
  'up-arrow-with-tail': 'arrow-up', 'down-arrow-with-tail': 'arrow-down', 'any-key': 'keyboard',
  'audio-file': 'file-audio', 'image-file': 'file-image', 'pdf-file': 'file-text',
  'create-new': 'file-plus', 'microphone': 'mic', 'paper-plane': 'send',
  'reset': 'rotate-ccw', 'stacked-levels': 'layers', 'sheets-in-box': 'archive',
  'three-horizontal-bars': 'menu', 'vertical-three-dots': 'more-vertical', 'horizontal-three-dots': 'more-horizontal',
  'enter': 'corner-down-left', 'install': 'download', 'uninstall': 'trash-2',
  'lines-of-text': 'align-left', 'price-tag-glyph': 'tag', 'tag-glyph': 'tag',
  'hashtag': 'hash', 'percent-sign-glyph': 'percent', 'graph-glyph': 'git-fork',
  'dot-network': 'git-fork', 'star-glyph': 'star', 'broken-link': 'unlink',
  'exit-fullscreen': 'minimize', 'expand-vertically': 'chevrons-up-down', 'forward-arrow': 'forward',
  'two-columns': 'columns-2', 'world': 'globe', 'clock-glyph': 'clock',
  'question-mark-glyph': 'help-circle',
};

// Obsidian's addIcon takes the svg's INNER content, drawn in a 100x100 box,
// and wraps it on use. Content that already has an <svg> root is kept as
// registered. Either way it is markup only: every DOM sink sanitizes it.
function _registeredIconSvg(iconId) {
  const raw = _iconRegistry[iconId];
  if (/^\s*<svg[\s>]/i.test(raw)) return raw;
  return `<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 100 100" class="svg-icon ${iconId.replace(/[^a-z0-9_-]/gi, '')}">${raw}</svg>`;
}

function _lookupIconSvg(iconId) {
  if (typeof iconId !== 'string' || !iconId) return '';
  if (typeof _iconRegistry[iconId] === 'string') return _registeredIconSvg(iconId);
  const lucide = window.__jasperLucideIcons;
  if (!lucide) return '';
  const bare = iconId.startsWith('lucide-') ? iconId.slice(7) : iconId;
  const stripped = !Object.prototype.hasOwnProperty.call(lucide, bare)
    && Object.prototype.hasOwnProperty.call(_LEGACY_ICONS, bare) ? _LEGACY_ICONS[bare] : bare;
  const inner = Object.prototype.hasOwnProperty.call(lucide, stripped) ? lucide[stripped] : null;
  if (typeof inner !== 'string' || !inner) return '';
  return `<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" class="svg-icon lucide-${stripped.replace(/[^a-z0-9-]/gi, '')}">${inner}</svg>`;
}

function getIcon(iconId) {
  return _lookupIconSvg(iconId);
}

// Obsidian's `require('obsidian').getIcon(id)` returns a live SVGSVGElement (or null).
function getIconElement(iconId) {
  const svg = _lookupIconSvg(iconId);
  if (typeof svg !== 'string' || !svg) return null;
  if (typeof DOMPurify === 'undefined' || !DOMPurify?.sanitize) return null;
  const tpl = document.createElement('template');
  tpl.innerHTML = DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } });
  const el = tpl.content.querySelector('svg');
  return el || null;
}

function getIconIds() {
  const custom = Object.keys(_iconRegistry);
  const lucide = window.__jasperLucideIcons ? Object.keys(window.__jasperLucideIcons).map(k => `lucide-${k}`) : [];
  return custom.concat(lucide);
}

function setIcon(parentEl, iconId) {
  if (!parentEl) return;
  const svg = _lookupIconSvg(iconId);
  if (typeof svg !== 'string' || !svg) { parentEl.empty?.(); return; }
  // Always sanitize at the innerHTML sink via DOMPurify SVG profile.
  if (typeof DOMPurify !== 'undefined' && DOMPurify && DOMPurify.sanitize) {
    parentEl.innerHTML = DOMPurify.sanitize(svg, {
      USE_PROFILES: { svg: true, svgFilters: true },
    });
  } else {
    parentEl.empty?.();
  }
}
