/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_import_options.js
   Per-format options, advanced (template / attachments) fields
   and the API-token field of the "Import notes" modal.
   Loaded before modals_import.js, which calls these helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The option list comes from the backend (`import_formats` → `options`),
// which mirrors the engine's own parser; nothing here hard-codes a format.
// Option keys are engine identifiers: they are escaped into attributes and
// used only to look up labels (`import.opt.<key>`), never as markup.
//
// Security: an API token is written once through `keychain_set` and never
// read back (the keychain is write-only from the webview); the input is
// cleared after saving. import_run reads it on the Rust side.

const _impOpt = {
  tokenNames: new Set(), // keychain names already stored
};

/** Markup for the options / advanced / token sections (inserted in the form). */
function _importOptionsMarkup() {
  return `
      <div class="import-token hidden" data-role="token-section">
        <label class="vault-field-label" for="import-token" data-i18n-text="import.token_label">Access token</label>
        <div class="vault-field-row">
          <input type="password" id="import-token" data-role="token" autocomplete="off" data-i18n-placeholder="import.token_placeholder" />
          <button class="settings-btn" data-role="token-save" data-i18n-text="import.token_save">Save token</button>
        </div>
        <div class="vault-field-label" data-role="token-status"></div>
      </div>
      <div class="import-options hidden" data-role="options-section">
        <span class="vault-field-label" data-i18n-text="import.options_label">Options</span>
        <div data-role="options"></div>
      </div>
      <details class="import-advanced hidden" data-role="advanced">
        <summary data-i18n-text="import.advanced_label">Advanced</summary>
        <div data-role="adv-note">
          <label class="vault-field-label" for="import-note-template" data-i18n-text="import.note_template_label">Note template</label>
          <textarea id="import-note-template" data-role="note-template" rows="4" spellcheck="false"></textarea>
          <div class="vault-field-label" data-i18n-text="import.template_help"></div>
        </div>
        <div data-role="adv-title">
          <label class="vault-field-label" for="import-title-template" data-i18n-text="import.title_template_label">Title template</label>
          <input type="text" id="import-title-template" data-role="title-template" autocomplete="off" spellcheck="false" />
        </div>
        <div data-role="adv-attach">
          <label class="vault-field-label" for="import-attachments" data-i18n-text="import.attachments_label">Attachments folder</label>
          <input type="text" id="import-attachments" data-role="attachments" autocomplete="off" data-i18n-placeholder="import.attachments_placeholder" />
        </div>
      </details>`;
}

function _importWireOptions() {
  _importEl('token-save').addEventListener('click', _importSaveToken);
}

/** A label for an option: its translation, or the raw key if none exists. */
function _importOptLabel(key) {
  const k = `import.opt.${key}`;
  const t = I18n.t(k);
  return t && t !== k ? t : key;
}

function _importOptControl(opt) {
  const id = `import-opt-${opt.key.replace(/[^A-Za-z0-9_-]/g, '-')}`;
  const key = _escapeHtml(opt.key);
  const label = _escapeHtml(_importOptLabel(opt.key));
  if (opt.type === 'bool') {
    return `<label class="vault-copy-option"><input type="checkbox" id="${id}" data-opt="${key}" data-type="bool"${opt.default ? ' checked' : ''} /><span>${label}</span></label>`;
  }
  if (opt.type === 'choice') {
    const options = (opt.values || []).map(v => {
      const vl = _escapeHtml(_importOptLabel(`${opt.key}.${v}`));
      return `<option value="${_escapeHtml(v)}"${v === opt.default ? ' selected' : ''}>${vl}</option>`;
    }).join('');
    return `<label class="vault-field-label" for="${id}">${label}</label>
      <select class="settings-select" id="${id}" data-opt="${key}" data-type="choice">${options}</select>`;
  }
  if (opt.type === 'number') {
    return `<label class="vault-field-label" for="${id}">${label}</label>
      <input type="number" id="${id}" data-opt="${key}" data-type="number" min="${Number(opt.min) || 0}" value="${Number(opt.default) || 0}" />`;
  }
  return `<label class="vault-field-label" for="${id}">${label}</label>
    <input type="text" id="${id}" data-opt="${key}" data-type="text" autocomplete="off" spellcheck="false" value="${_escapeHtml(opt.default || '')}" />`;
}

/** Re-render the format-dependent sections for `f` (null = none chosen). */
function _importRenderOptions(f) {
  const opts = (f && f.options) || [];
  _importEl('options').innerHTML = opts.map(_importOptControl).join('');
  _importEl('options-section').classList.toggle('hidden', opts.length === 0);

  const shared = (f && f.shared) || {};
  _importEl('adv-note').classList.toggle('hidden', !shared.noteTemplate);
  _importEl('adv-title').classList.toggle('hidden', !shared.titleTemplate);
  _importEl('adv-attach').classList.toggle('hidden', !shared.attachmentsSubfolder);
  const anyShared = !!(shared.noteTemplate || shared.titleTemplate || shared.attachmentsSubfolder);
  _importEl('advanced').classList.toggle('hidden', !anyShared);

  const isApi = !!(f && f.tokenName);
  _importEl('token-section').classList.toggle('hidden', !isApi);
  _importEl('token').value = '';
  _importSyncTokenStatus(f);
}

/** Refresh which tokens are stored (names only), then the status line. */
async function _importLoadTokenNames() {
  try {
    _impOpt.tokenNames = new Set((await api.keychainList()) || []);
  } catch (_) {
    _impOpt.tokenNames = new Set();
  }
}

function _importHasToken(f) {
  return !!(f && f.tokenName && _impOpt.tokenNames.has(f.tokenName));
}

function _importSyncTokenStatus(f) {
  if (!f || !f.tokenName) return;
  const key = _importHasToken(f) ? 'import.token_saved' : 'import.token_missing';
  _importEl('token-status').innerHTML = _escapeHtml(I18n.t(key));
}

async function _importSaveToken() {
  const f = _importFormat(_importEl('format').value);
  const input = _importEl('token');
  const value = input.value.trim();
  if (!f || !f.tokenName || !value) return;
  try {
    await api.keychainSet(f.tokenName, value);
  } catch (err) {
    showToast(`${I18n.t('import.failed')}: ${err.message || err.code}`);
    return;
  }
  input.value = ''; // never keep the secret in the DOM
  _impOpt.tokenNames.add(f.tokenName);
  _importSyncTokenStatus(f);
  _importSyncForm();
}

/** Collect the run options for `f` in the shape import_run expects. */
function _importCollectOptions(f) {
  const formatOptions = {};
  document.querySelectorAll('#import-modal [data-role="options"] [data-opt]').forEach(el => {
    const key = el.dataset.opt;
    switch (el.dataset.type) {
      case 'bool': formatOptions[key] = el.checked; break;
      case 'number': {
        const n = Number(el.value);
        if (Number.isFinite(n)) formatOptions[key] = n;
        break;
      }
      default: formatOptions[key] = el.value;
    }
  });
  const shared = (f && f.shared) || {};
  const text = (role, on) => {
    if (!on) return null;
    const v = _importEl(role).value;
    return v.trim() ? v : null;
  };
  return {
    noteTemplate: text('note-template', shared.noteTemplate),
    titleTemplate: text('title-template', shared.titleTemplate),
    attachmentsSubfolder: text('attachments', shared.attachmentsSubfolder),
    formatOptions,
  };
}
