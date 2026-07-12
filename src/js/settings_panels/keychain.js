/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/keychain.js
   Keychain settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.keychain = `
    <div style="display:flex;align-items:center;justify-content:space-between;margin-top:20px;margin-bottom:16px">
      <span style="font-size:14px;font-weight:600" id="setting-keychain-heading" data-i18n-text="settings.keychain.secrets_heading">Secrets</span>
      <button class="settings-btn" style="margin-right:16px" aria-labelledby="setting-keychain-heading">+</button>
    </div>
    <div class="empty-state" data-i18n-text="settings.keychain.secrets_desc" style="background:var(--panel-bg);border-radius:6px;padding:24px;text-align:center">
      No secrets have been added. Secrets are used to store information like API keys and passwords that plugins can use.
    </div>
  `;
