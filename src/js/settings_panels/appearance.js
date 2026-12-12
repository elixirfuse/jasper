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
        <div class="accent-swatches" role="group" aria-label="Accent color presets" data-i18n-aria-label="settings.appearance.accent_presets">
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#c04a27" title="Jasper" aria-label="Jasper" data-i18n-title="settings.appearance.accent_jasper" data-i18n-aria-label="settings.appearance.accent_jasper" style="--swatch: #c04a27"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#1e7e5a" title="Malachite" aria-label="Malachite" data-i18n-title="settings.appearance.accent_malachite" data-i18n-aria-label="settings.appearance.accent_malachite" style="--swatch: #1e7e5a"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#2d66c8" title="Lapis" aria-label="Lapis" data-i18n-title="settings.appearance.accent_lapis" data-i18n-aria-label="settings.appearance.accent_lapis" style="--swatch: #2d66c8"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#9a6012" title="Ochre" aria-label="Ochre" data-i18n-title="settings.appearance.accent_ochre" data-i18n-aria-label="settings.appearance.accent_ochre" style="--swatch: #9a6012"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#7c3aed" title="Amethyst" aria-label="Amethyst" data-i18n-title="settings.appearance.accent_amethyst" data-i18n-aria-label="settings.appearance.accent_amethyst" style="--swatch: #7c3aed"></button>
          <button type="button" class="accent-swatch-btn" data-accent-swatch="#575d68" title="Graphite" aria-label="Graphite" data-i18n-title="settings.appearance.accent_graphite" data-i18n-aria-label="settings.appearance.accent_graphite" style="--swatch: #575d68"></button>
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
        <div class="settings-item-label" id="interface-font-select-lbl" data-i18n-text="settings.appearance.interface_font_label">Interface font</div>
        <div class="settings-item-desc" id="interface-font-select-desc" data-i18n-text="settings.appearance.interface_font_desc">Font for menus, sidebars and buttons.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="interface-font-select" aria-labelledby="interface-font-select-lbl" aria-describedby="interface-font-select-desc">
          <option value="" data-i18n-text="settings.appearance.font_family_default">System default</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="monospace-font-select-lbl" data-i18n-text="settings.appearance.monospace_font_label">Monospace font</div>
        <div class="settings-item-desc" id="monospace-font-select-desc" data-i18n-text="settings.appearance.monospace_font_desc">Font for code and source mode.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="monospace-font-select" aria-labelledby="monospace-font-select-lbl" aria-describedby="monospace-font-select-desc">
          <option value="" data-i18n-text="settings.appearance.font_family_default">System default</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-reduce-motion-lbl" data-i18n-text="settings.appearance.reduce_motion_label">Reduce motion</div>
        <div class="settings-item-desc" id="setting-reduce-motion-desc" data-i18n-text="settings.appearance.reduce_motion_desc">Turn off interface animations.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-reduce-motion" aria-labelledby="setting-reduce-motion-lbl" aria-describedby="setting-reduce-motion-desc">
          <option value="auto" data-i18n-text="settings.appearance.reduce_motion_auto">Follow system</option>
          <option value="on" data-i18n-text="settings.appearance.reduce_motion_on">On</option>
          <option value="off" data-i18n-text="settings.appearance.reduce_motion_off">Off</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="font-size-slider-lbl" data-i18n-text="settings.appearance.font_size_label">Font size</div>
        <div class="settings-item-desc" id="font-size-slider-desc" data-i18n-text="settings.appearance.font_size_desc">Font size in pixels that affects editing and reading views.</div>
      </div>
      <div class="settings-item-control settings-item-control--row">
        <input type="range" class="settings-range" min="10" max="72" value="16" id="font-size-slider" aria-labelledby="font-size-slider-lbl" aria-describedby="font-size-slider-desc" />
        <span class="font-size-readout" id="font-size-value">16px</span>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.appearance.snippets_section">CSS snippets</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-snippets-lbl" data-i18n-text="settings.appearance.snippets_label">CSS snippets</div>
        <div class="settings-item-desc" id="setting-appearance-snippets-desc" data-i18n-text="settings.appearance.snippets_desc">Apply your own CSS from .jasper/snippets. Snippets synced from another device stay off here until you turn them on.</div>
      </div>
      <div class="settings-item-control settings-item-control--row">
        <button class="settings-btn" id="css-snippets-reload" data-i18n-text="settings.appearance.snippets_reload">Reload</button>
        <button class="settings-btn" id="css-snippets-open-folder" data-i18n-text="settings.appearance.snippets_open_folder">Open folder</button>
      </div>
    </div>
    <div class="css-snippets-list" id="css-snippets-list" aria-labelledby="setting-appearance-snippets-lbl"></div>
    <div class="settings-group-heading platform-non-mac-only" data-i18n-text="settings.appearance.advanced_section">Advanced</div>
    <div class="settings-item platform-non-mac-only">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-appearance-gpu-lbl" data-i18n-text="settings.appearance.gpu_label">Hardware acceleration</div>
        <div class="settings-item-desc" id="setting-appearance-gpu-desc" data-i18n-text="settings.appearance.gpu_desc">Uses your GPU to accelerate rendering. Restart Jasper to apply changes.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-gpu" aria-labelledby="setting-appearance-gpu-lbl" aria-describedby="setting-appearance-gpu-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `;
