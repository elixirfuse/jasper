/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/keychain.js
   Keychain settings panel: named secrets in the OS credential store
   (keychain.rs). Values are write-only: the panel can add, overwrite and
   delete, but never read a value back.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.keychain = `
    <div class="settings-subheader">
      <span class="settings-subheader-title" id="setting-keychain-heading" data-i18n-text="settings.keychain.secrets_heading">Secrets</span>
      <button class="settings-btn settings-subheader-action" id="keychain-add-btn" title="Add secret" data-i18n-title="settings.keychain.add_title" data-i18n-aria-label="settings.keychain.add_title" aria-label="Add secret">+</button>
    </div>
    <form class="settings-item keychain-form" id="keychain-form" hidden>
      <div class="settings-item-control keychain-form-fields">
        <input type="text" class="settings-input" id="keychain-name" maxlength="64" autocomplete="off" spellcheck="false" placeholder="Secret name" data-i18n-placeholder="settings.keychain.name_placeholder" />
        <input type="password" class="settings-input" id="keychain-value" autocomplete="new-password" placeholder="Secret value" data-i18n-placeholder="settings.keychain.value_placeholder" />
        <button type="submit" class="settings-btn primary" data-i18n-text="settings.keychain.save_btn">Save</button>
        <button type="button" class="settings-btn" id="keychain-cancel" data-i18n-text="settings.keychain.cancel_btn">Cancel</button>
      </div>
    </form>
    <div id="keychain-list"></div>
    <div class="empty-state settings-empty-card" id="keychain-empty" data-i18n-text="settings.keychain.secrets_desc">
      No secrets have been added. Secrets are used to store information like API keys and passwords that plugins can use.
    </div>
  `;

function _renderKeychainList(names) {
  const list = $('keychain-list');
  const empty = $('keychain-empty');
  if (!list) return;
  list.innerHTML = names.map(n => {
    const safe = _escapeHtml(n);
    return `
      <div class="settings-item">
        <div class="settings-item-info"><div class="settings-item-label">${safe}</div></div>
        <div class="settings-item-control">
          <button class="settings-icon-btn settings-icon-btn--danger keychain-delete-btn" data-name="${safe}" title="Delete secret" data-i18n-title="settings.keychain.delete_title" aria-label="Delete secret">🗑</button>
        </div>
      </div>`;
  }).join('');
  if (empty) empty.hidden = names.length > 0;
  translateDOMTree(list);
}

async function _refreshKeychain() {
  let names = [];
  try {
    names = await api.keychainList();
  } catch (err) {
    showToast(I18n.t('settings.keychain.error', { message: err.message || err.code }));
  }
  _renderKeychainList(Array.isArray(names) ? names : []);
}

// Wire the freshly rendered panel. Called from renderSettingsPanel.
function _initKeychainPanel() {
  const form = $('keychain-form');
  const addBtn = $('keychain-add-btn');
  const nameEl = $('keychain-name');
  const valueEl = $('keychain-value');
  if (!form || !addBtn) return;
  const closeForm = () => {
    form.hidden = true;
    nameEl.value = '';
    valueEl.value = ''; // do not leave the secret in the DOM
  };
  addBtn.addEventListener('click', () => {
    form.hidden = false;
    nameEl.focus();
  });
  $('keychain-cancel').addEventListener('click', closeForm);
  form.addEventListener('submit', async (e) => {
    e.preventDefault();
    const name = nameEl.value.trim();
    const value = valueEl.value;
    if (!name || !value) return;
    try {
      await api.keychainSet(name, value);
      closeForm();
      showToast(I18n.t('settings.keychain.saved', { name }));
      _refreshKeychain();
    } catch (err) {
      showToast(I18n.t('settings.keychain.error', { message: err.message || err.code }));
    }
  });
  $('keychain-list').addEventListener('click', async (e) => {
    const btn = e.target.closest('.keychain-delete-btn');
    if (!btn) return;
    const name = btn.getAttribute('data-name');
    if (!(await window.confirm(I18n.t('settings.keychain.delete_confirm', { name })))) return;
    try {
      await api.keychainDelete(name);
      _refreshKeychain();
    } catch (err) {
      showToast(I18n.t('settings.keychain.error', { message: err.message || err.code }));
    }
  });
  if (window.__TAURI__) _refreshKeychain();
}
