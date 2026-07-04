/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/hotkeys.js
   Hotkeys settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.hotkeys = `
    <div style="display:flex;align-items:center;gap:8px;margin-bottom:16px">
      <input type="text" id="hotkeys-filter" placeholder="Filter..." style="flex:1;padding:6px 10px" />
      <button class="settings-btn" id="hotkeys-reset-all" title="Restore all hotkeys to their defaults">Reset all</button>
    </div>
    <div id="hotkeys-panel"><!-- rows rendered dynamically by renderHotkeysPanel() --></div>
  `;
