/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/general.js
   General settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.general = `
    <div class="settings-group-heading">App</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">App version</div>
      </div>
      <div class="settings-item-control">
        <span style="color:var(--text-muted);font-size:13px">0.1.0</span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Installer version</div>
      </div>
      <div class="settings-item-control">
        <span style="color:var(--text-muted);font-size:13px">0.1.0</span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Automatic updates</div>
        <div class="settings-item-desc">Automatically update Jasper when a new version is available</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-update" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Language</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Language</div>
        <div class="settings-item-desc">Change the display language.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-locale">
          <option value="auto">System Default</option>
          <option value="en">English</option>
          <option value="es">Español</option>
          <option value="zh">中文</option>
          <option value="fr">Français</option>
          <option value="de">Deutsch</option>
          <option value="ja">日本語</option>
        </select>
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Command line interface (CLI)</div>
        <div class="settings-item-desc">Run a local socket so the <code>jasper</code> command can open files, search, and run commands in this instance.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-cli-enabled" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Register CLI on PATH</div>
        <div class="settings-item-desc">Install a <code>jasper</code> launcher on your PATH (symlink on macOS/Linux) so it can be run from any terminal.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-register-cli">Register</button>
      </div>
    </div>
  `;
