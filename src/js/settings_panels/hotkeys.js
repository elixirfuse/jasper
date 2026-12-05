/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/hotkeys.js
   Hotkeys settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.hotkeys = `
    <div class="settings-filter-row">
      <input type="text" class="settings-input settings-input--flex" id="hotkeys-filter" placeholder="Filter..." aria-label="Filter hotkeys" data-i18n-placeholder="settings.hotkeys.filter_placeholder" data-i18n-aria-label="settings.hotkeys.filter_placeholder" />
      <button class="settings-btn" id="hotkeys-reset-all" title="Restore all hotkeys to their defaults" data-i18n-title="settings.hotkeys.reset_all_title" data-i18n-text="settings.hotkeys.reset_all_btn">Reset all</button>
    </div>
    <div id="hotkeys-panel"><!-- rows rendered dynamically by renderHotkeysPanel() --></div>
  `;
