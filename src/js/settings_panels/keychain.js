/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/keychain.js
   Keychain settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.keychain = `
    <div class="settings-subheader">
      <span class="settings-subheader-title" id="setting-keychain-heading" data-i18n-text="settings.keychain.secrets_heading">Secrets</span>
      <button class="settings-btn settings-subheader-action" aria-labelledby="setting-keychain-heading">+</button>
    </div>
    <div class="empty-state settings-empty-card" data-i18n-text="settings.keychain.secrets_desc">
      No secrets have been added. Secrets are used to store information like API keys and passwords that plugins can use.
    </div>
  `;
