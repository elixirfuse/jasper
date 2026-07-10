/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/hotkeys.js
   Hotkeys settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.hotkeys = `
    <div style="display:flex;align-items:center;gap:8px;margin-bottom:16px">
      <input type="text" id="hotkeys-filter" placeholder="Filter..." data-i18n-placeholder="settings.hotkeys.filter_placeholder" style="flex:1;padding:6px 10px" />
      <button class="settings-btn" id="hotkeys-reset-all" title="Restore all hotkeys to their defaults" data-i18n-title="settings.hotkeys.reset_all_title" data-i18n-text="settings.hotkeys.reset_all_btn">Reset all</button>
    </div>
    <div id="hotkeys-panel"><!-- rows rendered dynamically by renderHotkeysPanel() --></div>
  `;
