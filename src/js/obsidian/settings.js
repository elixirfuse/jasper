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
    this.containerEl.className = 'plugin-setting-tab';
  }
  get id() { return this.plugin?.manifest?.id || 'plugin-settings'; }
  get name() { return this.plugin?.manifest?.name || 'Plugin'; }
  display() {}
  hide() {}
}

class Setting {
  constructor(containerEl) {
    this.containerEl = containerEl;
    this.components = [];
    this.disabled = false;
    this.id = null;
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'settings-item';
    this.infoEl = document.createElement('div');
    this.infoEl.className = 'settings-item-info';
    this.controlEl = document.createElement('div');
    this.controlEl.className = 'settings-item-control';
    // Obsidian creates both up front; plugins read and mutate them directly,
    // sometimes before (or without ever) calling setName/setDesc.
    this.nameEl = document.createElement('div');
    this.nameEl.className = 'settings-item-label';
    this.descEl = document.createElement('div');
    this.descEl.className = 'settings-item-desc';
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
  setClass(cls) { if (cls) this.settingEl.classList.add(cls); return this; }
  setHeading() { this.settingEl.classList.add('setting-item-heading'); return this; }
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
    const input = document.createElement('input');
    input.type = 'text';
    input.className = 'settings-input';
    this.controlEl.appendChild(input);
    const comp = new TextComponent(input);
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
    const ta = document.createElement('textarea');
    ta.className = 'settings-textarea';
    this.controlEl.appendChild(ta);
    const comp = new TextAreaComponent(ta);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addToggle(cb) {
    const label = document.createElement('label');
    label.className = 'toggle';
    const input = document.createElement('input');
    input.type = 'checkbox';
    const track = document.createElement('span');
    track.className = 'toggle-track';
    const knob = document.createElement('span');
    knob.className = 'toggle-knob';
    label.appendChild(input);
    label.appendChild(track);
    label.appendChild(knob);
    this.controlEl.appendChild(label);
    const comp = new ToggleComponent(input);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addDropdown(cb) {
    const select = document.createElement('select');
    select.className = 'settings-select';
    this.controlEl.appendChild(select);
    const comp = new DropdownComponent(select);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addButton(cb) {
    const btn = document.createElement('button');
    btn.className = 'settings-btn';
    this.controlEl.appendChild(btn);
    const comp = new ButtonComponent(btn);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addSlider(cb) {
    const input = document.createElement('input');
    input.type = 'range';
    this.controlEl.appendChild(input);
    const comp = new SliderComponent(input);
    this.components.push(comp);
    cb(comp);
    return this;
  }
  addColorPicker(cb) {
    const input = document.createElement('input');
    input.type = 'color';
    this.controlEl.appendChild(input);
    const comp = new ColorComponent(input);
    this.components.push(comp);
    cb(comp);
    return this;
  }
}

class TextComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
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
  constructor(inputEl) {
    super(inputEl);
    this.inputEl = inputEl;
  }
}

class ToggleComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
    this.disabled = false;
  }
  getValue() { return this.inputEl.checked; }
  setValue(v) { this.inputEl.checked = !!v; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.inputEl.disabled = this.disabled; return this; }
  setTooltip(tip) { if (this.inputEl?.parentElement) this.inputEl.parentElement.title = String(tip ?? ''); return this; }
  onChange(cb) {
    this.inputEl.addEventListener('change', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class DropdownComponent {
  constructor(selectEl) {
    this.selectEl = selectEl;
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
  constructor(buttonEl) {
    this.buttonEl = buttonEl;
    this.disabled = false;
  }
  setButtonText(text) { this.buttonEl.textContent = text; return this; }
  setIcon(icon) { if (typeof setIcon === 'function') setIcon(this.buttonEl, icon); return this; }
  setTooltip(tip) { this.buttonEl.title = String(tip ?? ''); this.buttonEl.setAttribute('aria-label', String(tip ?? '')); return this; }
  setClass(cls) { if (cls) this.buttonEl.classList.add(cls); return this; }
  setCta() { this.buttonEl.classList.add('primary', 'mod-cta'); return this; }
  removeCta() { this.buttonEl.classList.remove('primary', 'mod-cta'); return this; }
  setWarning() { this.buttonEl.classList.add('mod-warning'); this.buttonEl.style.color = 'var(--warning)'; return this; }
  setDisabled(disabled) { this.disabled = !!disabled; this.buttonEl.disabled = this.disabled; return this; }
  onClick(cb) {
    this.buttonEl.addEventListener('click', cb);
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SliderComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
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
  constructor(inputEl) {
    this.inputEl = inputEl;
    this.disabled = false;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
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
    this.headerInnerEl.textContent = String(heading ?? '');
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
