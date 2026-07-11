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
  }
  get id() { return this.plugin?.manifest?.id || 'plugin-settings'; }
  get name() { return this.plugin?.manifest?.name || 'Plugin'; }
  display() {}
  hide() {}
}

class Setting {
  constructor(containerEl) {
    this.containerEl = containerEl;
    this.settingEl = document.createElement('div');
    this.settingEl.className = 'settings-item';
    this.infoEl = document.createElement('div');
    this.infoEl.className = 'settings-item-info';
    this.controlEl = document.createElement('div');
    this.controlEl.className = 'settings-item-control';
    this.settingEl.appendChild(this.infoEl);
    this.settingEl.appendChild(this.controlEl);
    containerEl.appendChild(this.settingEl);
  }
  setName(name) {
    const label = document.createElement('div');
    label.className = 'settings-item-label';
    label.textContent = name;
    this.infoEl.appendChild(label);
    return this;
  }
  setDesc(desc) {
    const el = document.createElement('div');
    el.className = 'settings-item-desc';
    el.textContent = desc;
    this.infoEl.appendChild(el);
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
    cb(new TextComponent(input));
    return this;
  }
  addTextArea(cb) {
    const ta = document.createElement('textarea');
    ta.className = 'settings-textarea';
    this.controlEl.appendChild(ta);
    cb(new TextAreaComponent(ta));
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
    cb(new ToggleComponent(input));
    return this;
  }
  addDropdown(cb) {
    const select = document.createElement('select');
    select.className = 'settings-select';
    this.controlEl.appendChild(select);
    cb(new DropdownComponent(select));
    return this;
  }
  addButton(cb) {
    const btn = document.createElement('button');
    btn.className = 'settings-btn';
    this.controlEl.appendChild(btn);
    cb(new ButtonComponent(btn));
    return this;
  }
  addSlider(cb) {
    const input = document.createElement('input');
    input.type = 'range';
    this.controlEl.appendChild(input);
    cb(new SliderComponent(input));
    return this;
  }
  addColorPicker(cb) {
    const input = document.createElement('input');
    input.type = 'color';
    this.controlEl.appendChild(input);
    cb(new ColorComponent(input));
    return this;
  }
}

class TextComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  setPlaceholder(p) { this.inputEl.placeholder = p; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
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
  }
  getValue() { return this.inputEl.checked; }
  setValue(v) { this.inputEl.checked = !!v; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('change', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}

class DropdownComponent {
  constructor(selectEl) {
    this.selectEl = selectEl;
  }
  getValue() { return this.selectEl.value; }
  setValue(v) { this.selectEl.value = v; return this; }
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
  }
  setButtonText(text) { this.buttonEl.textContent = text; return this; }
  setCta() { this.buttonEl.classList.add('primary'); return this; }
  setWarning() { this.buttonEl.style.color = 'var(--warning)'; return this; }
  onClick(cb) {
    this.buttonEl.addEventListener('click', cb);
    return this;
  }
  then(cb) { cb(this); return this; }
}

class SliderComponent {
  constructor(inputEl) {
    this.inputEl = inputEl;
  }
  getValue() { return Number(this.inputEl.value); }
  setValue(v) { this.inputEl.value = v; return this; }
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
  }
  getValue() { return this.inputEl.value; }
  setValue(v) { this.inputEl.value = v; return this; }
  onChange(cb) {
    this.inputEl.addEventListener('input', () => cb(this.getValue()));
    return this;
  }
  then(cb) { cb(this); return this; }
}
