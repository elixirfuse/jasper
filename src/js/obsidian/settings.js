/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/settings.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Setting / SettingTab ────────────────────────────────────────────────

class SettingTab {
  constructor(app, plugin) {
    this.app = app;
    this.plugin = plugin;
    this.containerEl = document.createElement('div');
    // vertical-tab-content is Obsidian's class for a tab's container; plugin
    // CSS and DOM queries target it.
    this.containerEl.className = 'vertical-tab-content plugin-setting-tab';
  }
  // Manifest-derived defaults that subclasses may overwrite: Smart Connections
  // assigns `this.id` / `this.name` in its constructor, which threw "Attempted
  // to assign to readonly property" against getter-only accessors.
  get id() { return this._id ?? (this.plugin?.manifest?.id || 'plugin-settings'); }
  set id(v) { this._id = v; }
  get name() { return this._name ?? (this.plugin?.manifest?.name || 'Plugin'); }
  set name(v) { this._name = v; }
  display() {}
  hide() {}
}

// Obsidian's component constructors take a CONTAINER and create their own
// control (`new ButtonComponent(modal.contentEl)`); Jasper's first shim took
// the control itself. Accept both: an element of the right kind is used as is,
// anything else is a container the new control is appended to.
function _obsidianControlEl(arg, tag, type) {
  if (arg && arg.tagName === tag.toUpperCase() && (!type || arg.type === type)) return arg;
  const el = document.createElement(tag);
  if (type) el.type = type;
  if (arg && typeof arg.appendChild === 'function') arg.appendChild(el);
  return el;
}

// Rows carry both Obsidian's class names (plugin CSS and queries) and Jasper's
// (the app's own settings styling).
class Setting {
  constructor(containerEl) {
    this.containerEl = containerEl;
    this.components = [];
    this.disabled = false;
    this.id = null;
    this.errorEl = null;
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'setting-item settings-item';
    this.infoEl = document.createElement('div');
    this.infoEl.className = 'setting-item-info settings-item-info';
    this.controlEl = document.createElement('div');
    this.controlEl.className = 'setting-item-control settings-item-control';
    // Obsidian creates both up front; plugins read and mutate them directly,
    // sometimes before (or without ever) calling setName/setDesc.
    this.nameEl = document.createElement('div');
    this.nameEl.className = 'setting-item-name settings-item-label';
    this.descEl = document.createElement('div');
    this.descEl.className = 'setting-item-description settings-item-desc';
    this.infoEl.appendChild(this.nameEl);
    this.infoEl.appendChild(this.descEl);
    this.settingEl.appendChild(this.infoEl);
    this.settingEl.appendChild(this.controlEl);
    containerEl.appendChild(this.settingEl);
  }
  setId(id) {
    this.id = id;
    if (id != null) this.settingEl.dataset.settingId = String(id);
    else delete this.settingEl.dataset.settingId;
    return this;
  }
  setClass(cls) {
    const list = String(cls ?? '').split(/\s+/).filter(Boolean);
    if (list.length) this.settingEl.classList.add(...list);
    return this;
  }
  setHeading() { this.settingEl.classList.add('setting-item-heading'); return this; }
  // Obsidian's Setting.then(cb): Style Settings and Kanban chain through it.
  then(cb) { if (typeof cb === 'function') cb(this); return this; }
  setDisabled(disabled) {
    this.disabled = !!disabled;
    this.settingEl.classList.toggle('is-disabled', this.disabled);
    for (const c of this.components) { if (typeof c?.setDisabled === 'function') c.setDisabled(this.disabled); }
    return this;
  }
  setName(name) {
    if (name instanceof Node) this.nameEl.replaceChildren(name);
    else this.nameEl.textContent = name ?? '';
    return this;
  }
  setDesc(desc) {
    if (desc instanceof Node) this.descEl.replaceChildren(desc);
    else this.descEl.textContent = desc ?? '';
    return this;
  }
  addComponent(cb) {
    const comp = cb(this.controlEl);
    if (comp) this.components.push(comp);
    return this;
  }
  setTooltip(tip) {
    this.settingEl.title = tip;
    return this;
  }
  addText(cb) {
    const comp = new TextComponent(this.controlEl);
    comp.inputEl.classList.add('settings-input');
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addSearch(cb) {
    const comp = new SearchComponent(this.controlEl);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addTextArea(cb) {
    const comp = new TextAreaComponent(this.controlEl);
    comp.inputEl.classList.add('settings-textarea');
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addToggle(cb) {
    this.settingEl.classList.add('mod-toggle');
    const comp = new ToggleComponent(this.controlEl);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addDropdown(cb) {
    const comp = new DropdownComponent(this.controlEl);
    comp.selectEl.classList.add('settings-select');
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addButton(cb) {
    const comp = new ButtonComponent(this.controlEl);
    comp.buttonEl.classList.add('settings-btn');
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addSlider(cb) {
    const comp = new SliderComponent(this.controlEl);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addColorPicker(cb) {
    const comp = new ColorComponent(this.controlEl);
    this.components.push(comp);
    cb(comp);
    return this;
  }
}

class TextComponent {
  constructor(containerEl) {
    // A textarea arrives here already built by TextAreaComponent.
    this.inputEl = containerEl?.tagName === 'TEXTAREA' ? containerEl : _obsidianControlEl(containerEl, 'input');
    if (this.inputEl !== containerEl) this.inputEl.type = 'text';
    this.disabled = false;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  setPlaceholder(p) { this.inputEl.placeholder = p; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.inputEl.disabled = this.disabled; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SearchComponent extends TextComponent {
  constructor(containerOrInputEl) {
    let containerEl = null;
    let inputEl = containerOrInputEl;
    let clearButtonEl = null;
    if (containerOrInputEl && containerOrInputEl.tagName !== 'INPUT') {
      containerEl = document.createElement('div');
      containerEl.className = 'search-input-container';
      inputEl = document.createElement('input');
      inputEl.className = 'settings-input';
      clearButtonEl = document.createElement('div');
      clearButtonEl.className = 'search-input-clear-button';
      containerEl.appendChild(inputEl);
      containerEl.appendChild(clearButtonEl);
      containerOrInputEl.appendChild(containerEl);
    }
    inputEl.type = 'search';
    inputEl.setAttribute('enterkeyhint', 'search');
    inputEl.setAttribute('autocapitalize', 'off');
    inputEl.setAttribute('autocorrect', 'off');
    inputEl.setAttribute('spellcheck', 'false');
    super(inputEl);
    this.containerEl = containerEl;
    this.clearButtonEl = clearButtonEl;
    this._onChangeCallbacks = [];
    this.inputEl.addEventListener('input', () => this.onChanged());
    if (this.clearButtonEl) {
      this.clearButtonEl.addEventListener('mousedown', (e) => e.preventDefault());
      this.clearButtonEl.addEventListener('click', () => {
        if (this.disabled) return;
        this.inputEl.value = '';
        this.onChanged();
        this.inputEl.focus();
      });
    }
  }
  onChanged() {
    const val = this.getValue();
    for (const cb of this._onChangeCallbacks) cb(val);
  }
  onChange(cb) {
    if (typeof cb === 'function') this._onChangeCallbacks.push(cb);
    return this;
  }
  setClass(cls) {
    if (cls) (this.containerEl || this.inputEl).classList.add(cls);
    return this;
  }
  setDisabled(disabled) {
    super.setDisabled(disabled);
    if (this.containerEl) this.containerEl.classList.toggle('is-disabled', this.disabled);
    return this;
  }
}

class TextAreaComponent extends TextComponent {
  constructor(containerEl) {
    super(_obsidianControlEl(containerEl, 'textarea'));
  }
}

// Obsidian's toggle: div.checkbox-container (is-enabled when on) around a
// checkbox. Plugins also build bare .checkbox-container divs themselves, so
// the look lives on the container (plugins.css), not on the input.
class ToggleComponent {
  constructor(containerEl) {
    this.disabled = false;
    this._onChangeCallbacks = [];
    if (containerEl?.tagName === 'INPUT') {
      this.inputEl = containerEl;
      this.toggleEl = containerEl.parentElement || containerEl;
    } else {
      this.toggleEl = document.createElement('div');
      this.toggleEl.className = 'checkbox-container';
      this.inputEl = document.createElement('input');
      this.inputEl.type = 'checkbox';
      this.inputEl.tabIndex = 0;
      this.toggleEl.appendChild(this.inputEl);
      if (containerEl) containerEl.appendChild(this.toggleEl);
      this.toggleEl.addEventListener('click', (e) => {
        if (e.target === this.inputEl) return;
        e.preventDefault();
        this.onClick();
      });
    }
    // Keyboard (Space on the focused checkbox) toggles natively.
    this.inputEl.addEventListener('change', () => { this._sync(); this._fire(); });
  }
  getValue() { return this.inputEl.checked; }
  setValue(v) { this.inputEl.checked = !!v; this._sync(); return this; }
  setDisabled(disabled) {
    this.disabled = !!disabled;
    this.inputEl.disabled = this.disabled;
    this.toggleEl.classList.toggle('is-disabled', this.disabled);
    return this;
  }
  setTooltip(tip) { this.toggleEl.title = String(tip ?? ''); this.toggleEl.setAttribute('aria-label', String(tip ?? '')); return this; }
  onClick() {
    if (this.disabled) return;
    this.inputEl.checked = !this.inputEl.checked;
    this._sync();
    this._fire();
  }
  onChange(cb) {
    if (typeof cb === 'function') this._onChangeCallbacks.push(cb);
    return this;
  }
  _sync() { if (this.toggleEl !== this.inputEl) this.toggleEl.classList.toggle('is-enabled', this.inputEl.checked); }
  _fire() { const v = this.getValue(); for (const cb of this._onChangeCallbacks) cb(v); }
  then(cb) { cb(this); return this; }
}

class DropdownComponent {
  constructor(containerEl) {
    this.selectEl = _obsidianControlEl(containerEl, 'select');
    this.selectEl.classList.add('dropdown');
    this.disabled = false;
  }
  getValue() { return this.selectEl.value; }
  setValue(v) { this.selectEl.value = v; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.selectEl.disabled = this.disabled; return this; }
  addOption(value, display) {
    const opt = document.createElement('option');
    opt.value = value;
    opt.textContent = display;
    this.selectEl.appendChild(opt);
    return this;
  }
  addOptions(options) {
    for (const [value, display] of Object.entries(options)) {
      this.addOption(value, display);
    }
    return this;
  }
  onChange(cb) {
    this.selectEl.addEventListener('change', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class ButtonComponent {
  constructor(containerEl) {
    this.buttonEl = _obsidianControlEl(containerEl, 'button');
    this.disabled = false;
  }
  setButtonText(text) { this.buttonEl.textContent = text; return this; }
  setIcon(icon) { if (typeof setIcon === 'function') setIcon(this.buttonEl, icon); return this; }
  setTooltip(tip) { this.buttonEl.title = String(tip ?? ''); this.buttonEl.setAttribute('aria-label', String(tip ?? '')); return this; }
  setClass(cls) { if (cls) this.buttonEl.classList.add(cls); return this; }
  setCta() { this.buttonEl.classList.add('primary', 'mod-cta'); return this; }
  removeCta() { this.buttonEl.classList.remove('primary', 'mod-cta'); return this; }
  setWarning() { this.buttonEl.classList.add('mod-warning'); return this; }
  setDestructive() { this.buttonEl.classList.add('mod-destructive'); return this; }
  removeDestructive() { this.buttonEl.classList.remove('mod-destructive'); return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.buttonEl.disabled = this.disabled; return this; }
  onClick(cb) {
    this.buttonEl.addEventListener('click', cb);
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SliderComponent {
  constructor(containerEl) {
    this.inputEl = _obsidianControlEl(containerEl, 'input', 'range');
    this.inputEl.classList.add('slider');
    this.sliderEl = this.inputEl;
    this.disabled = false;
  }
  getValue() { return Number(this.inputEl.value); }
  setValue(v) { this.inputEl.value = v; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.inputEl.disabled = this.disabled; return this; }
  setLimits(min, max, step) {
    this.inputEl.min = min;
    this.inputEl.max = max;
    this.inputEl.step = step || '1';
    return this;
  }
  setDynamicTooltip() { return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class ColorComponent {
  constructor(containerEl) {
    this.inputEl = _obsidianControlEl(containerEl, 'input', 'color');
    this.colorPickerEl = this.inputEl;
    this.disabled = false;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  getValueRgb() {
    const [r, g, b] = [1, 3, 5].map(i => parseInt(this.getValue().slice(i, i + 2), 16));
    return { r, g, b };
  }
  setDisabled(disabled) { this.disabled = !!disabled; this.inputEl.disabled = this.disabled; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SettingGroup {
  constructor(containerEl) {
    this.settings = [];
    this.components = [];
    this.groupEl = document.createElement('div');
    this.groupEl.className = 'setting-group';
    this.headerEl = document.createElement('div');
    this.headerEl.className = 'settings-item setting-item setting-item-heading';
    this.headerInnerEl = document.createElement('div');
    this.headerInnerEl.className = 'settings-item-label setting-item-name';
    this.controlEl = document.createElement('div');
    this.controlEl.className = 'settings-item-control setting-item-control';
    this.headerEl.appendChild(this.headerInnerEl);
    this.headerEl.appendChild(this.controlEl);
    this.searchContainerEl = document.createElement('div');
    this.searchContainerEl.className = 'setting-group-search';
    this.searchContainerEl.tabIndex = -1;
    this.listEl = document.createElement('div');
    this.listEl.className = 'setting-items';
    this.groupEl.appendChild(this.searchContainerEl);
    this.groupEl.appendChild(this.listEl);
    if (containerEl) containerEl.appendChild(this.groupEl);
  }
  setHeading(heading) {
    if (heading instanceof Node) this.headerInnerEl.replaceChildren(heading);
    else this.headerInnerEl.textContent = String(heading ?? '');
    const show = !!heading || this.controlEl.childElementCount > 0;
    if (show && !this.headerEl.parentNode) {
      this.groupEl.prepend(this.headerEl);
    } else if (!show && this.headerEl.parentNode) {
      this.headerEl.remove();
    }
    return this;
  }
  addClass(...classes) {
    this.groupEl.classList.add(...classes);
    return this;
  }
  addSetting(cb) {
    const s = new Setting(this.listEl);
    this.settings.push(s);
    if (typeof cb === 'function') cb(s);
    return this;
  }
  addSearch(cb) {
    const s = new SearchComponent(this.searchContainerEl);
    this.components.push(s);
    if (typeof cb === 'function') cb(s);
    return this;
  }
  addSearchControl(cb) {
    const el = document.createElement('div');
    el.className = 'setting-group-search-control';
    this.searchContainerEl.appendChild(el);
    if (typeof cb === 'function') cb(el);
    return this;
  }
}
