/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/editor_suggest.js
   PopoverSuggest, AbstractInputSuggest, and EditorSuggest (Tier 2).
   ═══════════════════════════════════════════════════════ */

'use strict';

class PopoverSuggest {
  constructor(app, scope) {
    this.app = app;
    this.scope = scope || (typeof Scope === 'function' ? new Scope() : null);
    this.limit = 100;
    this.isOpen = false;
    this._items = [];
    this._selectedIdx = 0;
    // Moves on with every query and every close, so suggestions that arrive
    // late do not open a popover the user has left.
    this._querySeq = 0;
    this.suggestEl = document.createElement('div');
    this.suggestEl.className = 'suggestion-container plugin-editor-suggest hidden';
    this.suggestionsEl = document.createElement('div');
    this.suggestionsEl.className = 'suggestion';
    this.suggestEl.appendChild(this.suggestionsEl);
    this.suggestEl.addEventListener('mousedown', (e) => e.preventDefault());
    this._onDocClick = (e) => {
      if (this.isOpen && !this.suggestEl.contains(e.target)) this.close();
    };
  }
  open() {
    if (!this.isOpen) {
      this.isOpen = true;
      this.suggestEl.classList.remove('hidden');
      document.body.appendChild(this.suggestEl);
      document.addEventListener('mousedown', this._onDocClick);
    }
  }
  close() {
    this._querySeq++;
    if (this.isOpen) {
      this.isOpen = false;
      this.suggestEl.classList.add('hidden');
      this.suggestEl.remove();
      document.removeEventListener('mousedown', this._onDocClick);
    }
  }
  reposition(rect) {
    if (!rect) return;
    this.suggestEl.style.left = `${Math.max(4, Math.min(rect.left, window.innerWidth - 260))}px`;
    this.suggestEl.style.top = `${Math.max(4, Math.min(rect.bottom + 4, window.innerHeight - 200))}px`;
  }
  _renderItems(items) {
    this._items = Array.isArray(items) ? items.slice(0, this.limit > 0 ? this.limit : items.length) : [];
    this._selectedIdx = 0;
    this.suggestionsEl.innerHTML = '';
    if (!this._items.length) {
      this.close();
      return;
    }
    this._items.forEach((item, idx) => {
      const row = document.createElement('div');
      row.className = 'suggestion-item' + (idx === 0 ? ' is-selected' : '');
      row.addEventListener('mouseenter', () => this._setSelected(idx));
      row.addEventListener('click', (e) => this.selectSuggestion(item, e));
      this.renderSuggestion(item, row);
      this.suggestionsEl.appendChild(row);
    });
    this.open();
  }
  _setSelected(idx) {
    if (!this._items.length) return;
    this._selectedIdx = Math.max(0, Math.min(idx, this._items.length - 1));
    const rows = this.suggestionsEl.querySelectorAll('.suggestion-item');
    rows.forEach((r, i) => r.classList.toggle('is-selected', i === this._selectedIdx));
  }
  _handleKey(e) {
    // Enter and the arrows belong to the input method while it composes
    // (WebKit reports the ending Enter only as keyCode 229).
    if (e.isComposing || e.keyCode === 229) return false;
    if (!this.isOpen || !this._items.length) return false;
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      this._setSelected((this._selectedIdx + 1) % this._items.length);
      return true;
    }
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      this._setSelected((this._selectedIdx - 1 + this._items.length) % this._items.length);
      return true;
    }
    if (e.key === 'Enter' || e.key === 'Tab') {
      const chosen = this._items[this._selectedIdx];
      if (chosen !== undefined) {
        e.preventDefault();
        this.selectSuggestion(chosen, e);
        return true;
      }
    }
    if (e.key === 'Escape') {
      e.preventDefault();
      this.close();
      return true;
    }
    return false;
  }
  getSuggestions(_context) { return []; }
  renderSuggestion(value, el) { el.textContent = String(value ?? ''); }
  selectSuggestion(_value, _evt) { this.close(); }
}

class AbstractInputSuggest extends PopoverSuggest {
  constructor(app, inputEl) {
    super(app);
    this.inputEl = inputEl;
    if (inputEl) {
      inputEl.addEventListener('input', () => this._refresh());
      inputEl.addEventListener('keydown', (e) => { this._handleKey(e); });
      inputEl.addEventListener('blur', () => { setTimeout(() => this.close(), 120); });
    }
  }
  // The input may be a contenteditable element instead of a text field.
  getValue() {
    const el = this.inputEl;
    return (el && 'value' in el ? el.value : el?.textContent) || '';
  }
  setValue(value) {
    const el = this.inputEl;
    const text = String(value ?? '');
    if (el && 'value' in el) el.value = text;
    else if (el) el.textContent = text;
  }
  onSelect(callback) {
    this._selectCb = callback;
    return this;
  }
  selectSuggestion(value, evt) {
    this._selectCb?.(value, evt);
    this.close();
  }
  async _refresh() {
    const seq = ++this._querySeq;
    const res = this.getSuggestions(this.getValue());
    const items = res && typeof res.then === 'function' ? await res : res;
    if (seq !== this._querySeq) return;
    if (!items || !items.length) { this.close(); return; }
    this._renderItems(items);
    const rect = this.inputEl?.getBoundingClientRect?.();
    if (rect) this.reposition(rect);
  }
}

class EditorSuggest extends PopoverSuggest {
  constructor(app) {
    super(app);
    this.context = null;
    this.instructionsEl = document.createElement('div');
    this.instructionsEl.className = 'prompt-instructions';
  }
  setInstructions(instructions) {
    this.instructionsEl.innerHTML = '';
    if (Array.isArray(instructions) && instructions.length) {
      for (const inst of instructions) {
        const row = document.createElement('div');
        row.className = 'prompt-instruction';
        row.textContent = `${inst?.command || ''} ${inst?.purpose || ''}`.trim();
        this.instructionsEl.appendChild(row);
      }
      if (!this.instructionsEl.parentNode) this.suggestEl.appendChild(this.instructionsEl);
    } else {
      this.instructionsEl.remove();
    }
  }
  async trigger(editor, file, _retrigger) {
    const from = editor.getCursor('from');
    const to = editor.getCursor('to');
    if (from.line !== to.line || from.ch !== to.ch) {
      this.close();
      return false;
    }
    let triggerInfo = null;
    try {
      triggerInfo = this.onTrigger(from, editor, file);
    } catch (err) {
      console.warn('[plugins] EditorSuggest.onTrigger threw', err);
      this.close();
      return false;
    }
    if (!triggerInfo) {
      this.close();
      return false;
    }
    const ctx = {
      editor,
      file,
      start: triggerInfo.start,
      end: triggerInfo.end,
      query: triggerInfo.query,
    };
    this.context = ctx;
    const seq = ++this._querySeq;
    let list = [];
    try {
      const res = this.getSuggestions(ctx);
      list = res && typeof res.then === 'function' ? await res : res;
    } catch (err) {
      console.warn('[plugins] EditorSuggest.getSuggestions threw', err);
      list = [];
    }
    if (seq !== this._querySeq) return false;
    this.showSuggestions(Array.isArray(list) ? list : []);
    return true;
  }
  showSuggestions(values) {
    if (!values || !values.length) {
      this.close();
      return;
    }
    this._renderItems(values);
    this.updatePosition();
  }
  updatePosition() {
    if (!this.context) return;
    const ed = this.context.editor;
    const rect = ed.coordsAtPos?.(this.context.start) || ed.containerEl?.getBoundingClientRect?.();
    if (rect) this.reposition(rect);
  }
  close() {
    this.context = null;
    super.close();
  }
  onTrigger(_cursor, _editor, _file) { return null; }
}

window._triggerEditorSuggests = function _triggerEditorSuggests(leafId) {
  const suggests = window.__pluginApp?.workspace?.editorSuggest?._suggests;
  if (!Array.isArray(suggests) || suggests.length === 0) return;
  const mdView = window.__pluginApp.workspace.getActiveViewOfType?.(typeof MarkdownView === 'function' ? MarkdownView : 'markdown');
  const editor = mdView?.editor;
  const file = mdView?.file || null;
  if (!editor) return;
  void leafId;
  for (const s of suggests.slice()) {
    if (typeof s.trigger === 'function') {
      s.trigger(editor, file, false);
    }
  }
};

document.addEventListener('keydown', (e) => {
  const suggests = window.__pluginApp?.workspace?.editorSuggest?._suggests;
  if (!Array.isArray(suggests) || suggests.length === 0) return;
  for (const s of suggests) {
    if (s.isOpen && typeof s._handleKey === 'function' && s._handleKey(e)) {
      e.stopPropagation();
      return;
    }
  }
}, true);
