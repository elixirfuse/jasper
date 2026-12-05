/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/interface.js
   Interface settings panel: UI-chrome toggles (inline title, tab title bar,
   ribbon, status-bar edit-mode indicator). These rows previously lived under
   Appearance > Interface and Editor; control ids and i18n keys are unchanged,
   so the id-keyed handlers in events_settings.js and _applySettingsToPanel
   keep working wherever the row renders.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.interface = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-inline-title-lbl" data-i18n-text="settings.appearance.inline_title_label">Inline title</div>
        <div class="settings-item-desc" id="setting-appearance-inline-title-desc" data-i18n-text="settings.appearance.inline_title_desc">Display the filename as an editable title inline with the file contents.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-inline-title" aria-labelledby="setting-appearance-inline-title-lbl" aria-describedby="setting-appearance-inline-title-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-tab-bar-lbl" data-i18n-text="settings.appearance.tab_title_bar_label">Show tab title bar</div>
        <div class="settings-item-desc" id="setting-appearance-tab-bar-desc" data-i18n-text="settings.appearance.tab_title_bar_desc">Display the header at the top of every tab.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-tab-title-bar" aria-labelledby="setting-appearance-tab-bar-lbl" aria-describedby="setting-appearance-tab-bar-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-ribbon-lbl" data-i18n-text="settings.appearance.show_ribbon_label">Show ribbon</div>
        <div class="settings-item-desc" id="setting-appearance-ribbon-desc" data-i18n-text="settings.appearance.show_ribbon_desc">Display vertical toolbar on the side of the window.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked id="toggle-ribbon-setting" aria-labelledby="setting-appearance-ribbon-lbl" aria-describedby="setting-appearance-ribbon-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-show-status-lbl" data-i18n-text="settings.editor.show_status_label">Show editing mode in status bar</div>
        <div class="settings-item-desc" id="setting-editor-show-status-desc" data-i18n-text="settings.editor.show_status_desc">Show the editing mode toggle in the status bar.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-show-edit-status" aria-labelledby="setting-editor-show-status-lbl" aria-describedby="setting-editor-show-status-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-rtl-interface-lbl" data-i18n-text="settings.interface.rtl_label">Right-to-left interface</div>
        <div class="settings-item-desc" id="setting-rtl-interface-desc" data-i18n-text="settings.interface.rtl_desc">Lay out sidebars, tabs, and the status bar for right-to-left languages.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-rtl-interface" aria-labelledby="setting-rtl-interface-lbl" aria-describedby="setting-rtl-interface-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `;
