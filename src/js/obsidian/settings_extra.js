/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/settings_extra.js
   Additional Obsidian Settings UI components (Tier 1).
   ═══════════════════════════════════════════════════════ */

'use strict';

class BaseComponent {
  constructor() { this.disabled = false; }
  then(cb) { if (typeof cb === 'function') cb(this); return this; }
  setDisabled(disabled) { this.disabled = !!disabled; return this; }
}

class ValueComponent extends BaseComponent {
  getValue() { return undefined; }
  setValue(_v) { return this; }
}

class AbstractTextComponent extends ValueComponent {
  constructor(inputEl) {
    super();
    this.inputEl = inputEl;
    this._onChangeCallbacks = [];
    if (inputEl) {
      inputEl.addEventListener('input', () => this.onChanged());
    }
  }
  getValue() { return this.inputEl?.value ?? ''; }
  setValue(v) { if (this.inputEl) this.inputEl.value = v == null ? '' : String(v); return this; }
  setPlaceholder(p) { if (this.inputEl) this.inputEl.placeholder = String(p ?? ''); return this; }
  setDisabled(disabled) {
    super.setDisabled(disabled);
    if (this.inputEl) this.inputEl.disabled = this.disabled;
    return this;
  }
  onChanged() {
    const v = this.getValue();
    for (const cb of this._onChangeCallbacks) cb(v);
  }
  onChange(cb) {
    if (typeof cb === 'function') this._onChangeCallbacks.push(cb);
    return this;
  }
}

class ExtraButtonComponent extends BaseComponent {
  constructor(containerEl) {
    super();
    this.extraSettingsEl = document.createElement('button');
    this.extraSettingsEl.type = 'button';
    // No `settings-icon-btn`: that is Jasper's bordered chip; Obsidian's
    // extra button is a bare clickable-icon (styled in plugins.css).
    this.extraSettingsEl.className = 'clickable-icon extra-setting-button';
    this._onClick = null;
    this.extraSettingsEl.addEventListener('click', () => {
      if (!this.disabled && typeof this._onClick === 'function') this._onClick();
    });
    if (typeof setIcon === 'function') setIcon(this.extraSettingsEl, 'settings');
    if (containerEl) containerEl.appendChild(this.extraSettingsEl);
  }
  setDisabled(disabled) {
    super.setDisabled(disabled);
    this.extraSettingsEl.disabled = this.disabled;
    this.extraSettingsEl.classList.toggle('is-disabled', this.disabled);
    return this;
  }
  setTooltip(tooltip) {
    this.extraSettingsEl.title = String(tooltip ?? '');
    this.extraSettingsEl.setAttribute('aria-label', String(tooltip ?? ''));
    return this;
  }
  setIcon(icon) {
    if (typeof setIcon === 'function') setIcon(this.extraSettingsEl, icon);
    return this;
  }
  onClick(cb) {
    this._onClick = cb;
    return this;
  }
}

class MomentFormatComponent extends AbstractTextComponent {
  // Obsidian contract: a container (it extends TextComponent there).
  constructor(containerEl) {
    const inputEl = _obsidianControlEl(containerEl, 'input');
    if (inputEl !== containerEl) inputEl.type = 'text';
    super(inputEl);
    this.sampleEl = null;
    this.defaultFormat = '';
  }
  setDefaultFormat(defaultFormat) {
    this.defaultFormat = String(defaultFormat ?? '');
    this.updateSample();
    return this;
  }
  setSampleEl(sampleEl) {
    this.sampleEl = sampleEl;
    this.updateSample();
    return this;
  }
  setValue(v) {
    super.setValue(v);
    this.updateSample();
    return this;
  }
  onChanged() {
    this.updateSample();
    super.onChanged();
  }
  updateSample() {
    if (!this.sampleEl) return;
    const fmt = this.getValue() || this.defaultFormat;
    if (typeof window.moment === 'function' && fmt) {
      this.sampleEl.textContent = window.moment().format(fmt);
    } else {
      this.sampleEl.textContent = fmt;
    }
  }
}

// Obsidian 1.13: a read-only value (and optional warning status) on a row.
class DisplayValueComponent extends BaseComponent {
  constructor(containerEl) {
    super();
    this.valueEl = document.createElement('div');
    this.valueEl.className = 'setting-item-display-value';
    if (containerEl) containerEl.appendChild(this.valueEl);
  }
  setValue(value) { this.valueEl.textContent = value == null ? '' : String(value); return this; }
  setStatus(status) { this.valueEl.classList.toggle('mod-warning', status === 'warning'); return this; }
}

class ProgressBarComponent extends BaseComponent {
  constructor(containerEl) {
    super();
    this.progressBarEl = document.createElement('div');
    this.progressBarEl.className = 'setting-progress-bar';
    this.fillEl = document.createElement('div');
    this.fillEl.className = 'setting-progress-bar-fill';
    this.progressBarEl.appendChild(this.fillEl);
    this.value = 0;
    if (containerEl) containerEl.appendChild(this.progressBarEl);
  }
  getValue() { return this.value; }
  setValue(value) {
    this.value = Math.max(0, Math.min(100, Number(value) || 0));
    this.fillEl.style.width = `${this.value}%`;
    return this;
  }
}

if (typeof Setting === 'function') {
  Setting.prototype.addExtraButton = function (cb) {
    const comp = new ExtraButtonComponent(this.controlEl);
    this.components.push(comp);
    if (typeof cb === 'function') cb(comp);
    return this;
  };
  Setting.prototype.addMomentFormat = function (cb) {
    const comp = new MomentFormatComponent(this.controlEl);
    comp.inputEl.classList.add('settings-input');
    this.components.push(comp);
    if (typeof cb === 'function') cb(comp);
    return this;
  };
  Setting.prototype.addProgressBar = function (cb) {
    const comp = new ProgressBarComponent(this.controlEl);
    this.components.push(comp);
    if (typeof cb === 'function') cb(comp);
    return this;
  };
  // Obsidian 1.13: a persistent validation message below the row; the row
  // gets is-invalid while one shows. Homepage calls it from display().
  Setting.prototype.setErrorMessage = function (message) {
    const text = message == null ? '' : String(message);
    if (!this.errorEl && text) {
      this.errorEl = document.createElement('div');
      this.errorEl.className = 'setting-error setting-item-error';
      this.infoEl.appendChild(this.errorEl);
    }
    if (this.errorEl) {
      this.errorEl.textContent = text;
      this.errorEl.classList.toggle('hidden', !text);
    }
    this.settingEl.classList.toggle('is-invalid', !!text);
    return this;
  };
  // Removes the row's controls, keeping name and description.
  Setting.prototype.clear = function () {
    this.controlEl.replaceChildren();
    this.components = [];
    return this;
  };
  Setting.prototype.addDisplayValue = function (cb) {
    const comp = new DisplayValueComponent(this.controlEl);
    this.components.push(comp);
    if (typeof cb === 'function') cb(comp);
    return this;
  };
}

if (typeof SettingGroup === 'function') {
  SettingGroup.prototype.addExtraButton = function (cb) {
    const comp = new ExtraButtonComponent(this.controlEl);
    this.components.push(comp);
    if (typeof cb === 'function') cb(comp);
    // A header that only holds buttons still has to show.
    if (!this.headerEl.parentNode) this.groupEl.prepend(this.headerEl);
    return this;
  };
}

if (typeof SliderComponent === 'function') {
  Object.assign(SliderComponent.prototype, {
    // Jasper reports every drag step already; the flag is kept for readers.
    setInstant(instant) { this.instant = !!instant; return this; },
    setDisplayFormat(format) { this._displayFormat = typeof format === 'function' ? format : null; return this; },
    getValuePretty() {
      const v = this.getValue();
      return this._displayFormat ? String(this._displayFormat(v)) : String(v);
    },
  });
}
