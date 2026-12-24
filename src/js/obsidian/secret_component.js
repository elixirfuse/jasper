/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/secret_component.js
   Part of the Obsidian API shim: the settings control that links a keychain
   secret. The plugin stores the secret's name; the value stays in the
   keychain (app.secretStorage). Loads after obsidian.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _SECRET_ADD_OPTION = '\n'; // no secret id can contain a line break

class SecretComponent extends BaseComponent {
  constructor(app, containerEl) {
    super();
    this.app = app;
    this._value = '';
    this._changed = null;
    this.selectEl = document.createElement('select');
    this.selectEl.className = 'dropdown';
    this.selectEl.addEventListener('change', () => this._picked(this.selectEl.value));
    containerEl?.appendChild(this.selectEl);
    this._fill();
  }
  _fill() {
    const ids = this.app.secretStorage.listSecrets();
    // A linked secret that is gone (another device, deleted) stays visible.
    if (this._value && !ids.includes(this._value)) ids.unshift(this._value);
    this.selectEl.replaceChildren(
      new Option(I18n.t('settings.files.new_note_template_none'), ''),
      ...ids.map(id => new Option(id, id)),
      new Option(I18n.t('settings.keychain.add_title'), _SECRET_ADD_OPTION),
    );
    this.selectEl.value = this._value;
  }
  _picked(value) {
    if (value === _SECRET_ADD_OPTION) {
      this.selectEl.value = this._value;
      new _NewSecretModal(this.app, id => this._picked(id)).open();
      return;
    }
    this.setValue(value);
    this._changed?.(value || null);
  }
  getValue() { return this._value; }
  setValue(id) {
    this._value = id == null ? '' : String(id);
    this._fill();
    return this;
  }
  onChange(cb) {
    this._changed = cb;
    return this;
  }
  setDisabled(disabled) {
    this.selectEl.disabled = !!disabled;
    return super.setDisabled(disabled);
  }
}

class _NewSecretModal extends Modal {
  constructor(app, onSaved) {
    super(app);
    this._onSaved = onSaved;
  }
  onOpen() {
    this.titleEl.textContent = I18n.t('settings.keychain.add_title');
    const input = (key, type) => {
      const el = document.createElement('input');
      el.type = type;
      el.autocomplete = 'off';
      el.spellcheck = false;
      el.placeholder = I18n.t(key);
      el.setAttribute('aria-label', el.placeholder);
      new Setting(this.contentEl).setName(el.placeholder).controlEl.appendChild(el);
      return el;
    };
    const name = input('settings.keychain.name_placeholder', 'text');
    const value = input('settings.keychain.value_placeholder', 'password');
    new Setting(this.contentEl)
      .addButton(b => b.setButtonText(I18n.t('settings.keychain.cancel_btn')).onClick(() => this.close()))
      .addButton(b => b.setButtonText(I18n.t('settings.keychain.save_btn')).setCta().onClick(() => {
        const id = name.value.trim();
        if (!id || !value.value) return;
        try {
          this.app.secretStorage.setSecret(id, value.value);
        } catch (err) { // the id has other characters than a-z, 0-9 and -
          new Notice(I18n.t('settings.keychain.error', { message: err.message }));
          return;
        }
        this.close();
        this._onSaved(id);
      }));
    name.focus();
  }
  onClose() { this.contentEl.replaceChildren(); }
}

Object.assign(window.__obsidianModule, { SecretComponent });
