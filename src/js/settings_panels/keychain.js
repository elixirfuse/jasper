/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/keychain.js
   Keychain settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.keychain = `
    <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:16px">
      <span style="font-size:14px;font-weight:600">Secrets</span>
      <button class="settings-btn">+</button>
    </div>
    <div class="empty-state" style="background:var(--panel-bg);border-radius:6px;padding:24px;text-align:center">
      No secrets have been added. Secrets are used to store information like API keys and passwords that plugins can use.
    </div>
  `;
