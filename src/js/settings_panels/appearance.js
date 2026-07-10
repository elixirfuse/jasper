/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/appearance.js
   Appearance settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.appearance = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-theme-lbl" data-i18n-text="settings.appearance.theme_label">Base color scheme</div>
        <div class="settings-item-desc" id="setting-appearance-theme-desc" data-i18n-text="settings.appearance.theme_desc">Choose Jasper's default color scheme.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-color-scheme" aria-labelledby="setting-appearance-theme-lbl" aria-describedby="setting-appearance-theme-desc">
          <option value="system" data-i18n-text="settings.appearance.theme_system">Adapt to system</option>
          <option value="light" data-i18n-text="settings.appearance.theme_light">Light</option>
          <option value="dark" data-i18n-text="settings.appearance.theme_dark">Dark</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-accent-lbl" data-i18n-text="settings.appearance.accent_color_label">Accent color</div>
        <div class="settings-item-desc" id="setting-appearance-accent-desc" data-i18n-text="settings.appearance.accent_color_desc">Choose the accent color used throughout the app.</div>
      </div>
      <div class="settings-item-control" style="display:flex;align-items:center;gap:8px">
        <input type="color" id="accent-color-input" value="#7c3aed" aria-labelledby="setting-appearance-accent-lbl" aria-describedby="setting-appearance-accent-desc" style="width:32px;height:32px;border:none;background:none;cursor:pointer;padding:0" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-themes-lbl" data-i18n-text="settings.appearance.themes_label">Themes</div>
        <div class="settings-item-desc" id="setting-appearance-themes-desc" data-i18n-text="settings.appearance.themes_desc">Manage installed themes and browse community themes.</div>
      </div>
      <div class="settings-item-control" style="display:flex;gap:8px;align-items:center">
        <select class="settings-select" aria-labelledby="setting-appearance-themes-lbl" aria-describedby="setting-appearance-themes-desc"><option data-i18n-text="settings.appearance.themes_default">Default</option></select>
        <button class="settings-btn primary" data-i18n-text="settings.appearance.manage_btn" aria-labelledby="setting-appearance-themes-lbl">Manage</button>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.appearance.interface_section">Interface</div>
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
    <div class="settings-group-heading" data-i18n-text="settings.appearance.font_section">Font</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="font-family-select-lbl" data-i18n-text="settings.appearance.font_family_label">Font family</div>
        <div class="settings-item-desc" id="font-family-select-desc" data-i18n-text="settings.appearance.font_family_desc">Choose the font used for editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="font-family-select" aria-labelledby="font-family-select-lbl" aria-describedby="font-family-select-desc">
          <option value="" data-i18n-text="settings.appearance.font_family_default">System default</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="font-size-slider-lbl" data-i18n-text="settings.appearance.font_size_label">Font size</div>
        <div class="settings-item-desc" id="font-size-slider-desc" data-i18n-text="settings.appearance.font_size_desc">Font size in pixels that affects editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <input type="range" min="10" max="24" value="16" style="width:120px" id="font-size-slider" aria-labelledby="font-size-slider-lbl" aria-describedby="font-size-slider-desc" />
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.appearance.advanced_section">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-frame-lbl" data-i18n-text="settings.appearance.native_menus_label">Native menus</div>
        <div class="settings-item-desc" id="setting-appearance-frame-desc" data-i18n-text="settings.appearance.native_menus_desc">Menus throughout the app will match the operating system.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-frame" aria-labelledby="setting-appearance-frame-lbl" aria-describedby="setting-appearance-frame-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-gpu-lbl" data-i18n-text="settings.appearance.gpu_label">Hardware acceleration</div>
        <div class="settings-item-desc" id="setting-appearance-gpu-desc" data-i18n-text="settings.appearance.gpu_desc">Turns on Hardware Acceleration, which uses your GPU to make Jasper smoother.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-gpu" aria-labelledby="setting-appearance-gpu-lbl" aria-describedby="setting-appearance-gpu-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `;
