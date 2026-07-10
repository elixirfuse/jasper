/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/appearance.js
   Appearance settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.appearance = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Base color scheme</div>
        <div class="settings-item-desc">Choose Jasper's default color scheme.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-color-scheme">
          <option value="system">Adapt to system</option>
          <option value="light">Light</option>
          <option value="dark">Dark</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Accent color</div>
        <div class="settings-item-desc">Choose the accent color used throughout the app.</div>
      </div>
      <div class="settings-item-control" style="display:flex;align-items:center;gap:8px">
        <input type="color" id="accent-color-input" value="#7c3aed" style="width:32px;height:32px;border:none;background:none;cursor:pointer;padding:0" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Themes</div>
        <div class="settings-item-desc">Manage installed themes and browse community themes.</div>
      </div>
      <div class="settings-item-control" style="display:flex;gap:8px;align-items:center">
        <select class="settings-select"><option>Default</option></select>
        <button class="settings-btn primary">Manage</button>
      </div>
    </div>
    <div class="settings-group-heading">Interface</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Inline title</div>
        <div class="settings-item-desc">Display the filename as an editable title inline with the file contents.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-inline-title" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show tab title bar</div>
        <div class="settings-item-desc">Display the header at the top of every tab.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-tab-title-bar" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show ribbon</div>
        <div class="settings-item-desc">Display vertical toolbar on the side of the window.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked id="toggle-ribbon-setting" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Font</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" data-i18n-text="settings.appearance.font_family_label">Font family</div>
        <div class="settings-item-desc" data-i18n-text="settings.appearance.font_family_desc">Choose the font used for editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="font-family-select">
          <option value="" data-i18n-text="settings.appearance.font_family_default">System default</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Font size</div>
        <div class="settings-item-desc">Font size in pixels that affects editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <input type="range" min="10" max="24" value="16" style="width:120px" id="font-size-slider" />
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Native menus</div>
        <div class="settings-item-desc">Menus throughout the app will match the operating system.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-frame" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Hardware acceleration</div>
        <div class="settings-item-desc">Turns on Hardware Acceleration, which uses your GPU to make Jasper smoother.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-gpu" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `;
