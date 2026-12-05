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
      <div class="settings-item-control settings-item-control--row">
        <div class="accent-swatches" role="group" aria-label="Accent color presets">
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#c04a27" title="Jasper" aria-label="Jasper" style="--swatch: #c04a27"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#1e7e5a" title="Malachite" aria-label="Malachite" style="--swatch: #1e7e5a"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#2d66c8" title="Lapis" aria-label="Lapis" style="--swatch: #2d66c8"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#9a6012" title="Ochre" aria-label="Ochre" style="--swatch: #9a6012"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#7c3aed" title="Amethyst" aria-label="Amethyst" style="--swatch: #7c3aed"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#575d68" title="Graphite" aria-label="Graphite" style="--swatch: #575d68"></button>
        </div>
        <input type="color" class="settings-color-input" id="accent-color-input" value="#c04a27" aria-labelledby="setting-appearance-accent-lbl" aria-describedby="setting-appearance-accent-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-themes-lbl" data-i18n-text="settings.appearance.themes_label">Themes</div>
        <div class="settings-item-desc" id="setting-appearance-themes-desc" data-i18n-text="settings.appearance.themes_desc">Manage installed themes and browse community themes.</div>
      </div>
      <div class="settings-item-control settings-item-control--row">
        <select class="settings-select" id="setting-theme-select" aria-labelledby="setting-appearance-themes-lbl" aria-describedby="setting-appearance-themes-desc"></select>
        <button class="settings-btn" id="setting-theme-manage" data-i18n-text="settings.appearance.manage_btn" data-i18n-aria-label="settings.appearance.manage_themes_aria" aria-label="Manage themes">Manage</button>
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
        <div class="settings-item-label" id="reading-font-preset-lbl" data-i18n-text="settings.appearance.reading_font_label">Reading typography</div>
        <div class="settings-item-desc" id="reading-font-preset-desc" data-i18n-text="settings.appearance.reading_font_desc">Preset font voice for editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <div class="reading-preset-group" role="group" aria-labelledby="reading-font-preset-lbl">
          <button type="button" class="reading-preset-btn active" data-reading-preset="sans" data-i18n-text="settings.appearance.reading_font_sans">Studio Sans</button>
          <button type="button" class="reading-preset-btn" data-reading-preset="serif" data-i18n-text="settings.appearance.reading_font_serif">Editorial Serif</button>
          <button type="button" class="reading-preset-btn" data-reading-preset="mono" data-i18n-text="settings.appearance.reading_font_mono">Writer Mono</button>
        </div>
      </div>
    </div>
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
      <div class="settings-item-control settings-item-control--row">
        <input type="range" class="settings-range" min="10" max="24" value="16" id="font-size-slider" aria-labelledby="font-size-slider-lbl" aria-describedby="font-size-slider-desc" />
        <span class="font-size-readout" id="font-size-value">16px</span>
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
