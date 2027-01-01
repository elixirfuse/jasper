/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/general.js
   General settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.general = `
    <div class="settings-group-heading" data-i18n-text="settings.general.app_section">App</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" data-i18n-text="settings.general.app_version">App version</div>
      </div>
      <div class="settings-item-control">
        <span class="settings-meta-value" data-app-version></span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" data-i18n-text="settings.general.installer_version">Installer version</div>
      </div>
      <div class="settings-item-control">
        <span class="settings-meta-value" data-app-version></span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-auto-update-lbl" data-i18n-text="settings.general.auto_update">Automatic updates</div>
        <div class="settings-item-desc" id="setting-general-auto-update-desc" data-i18n-text="settings.general.auto_update_desc">Automatically update Jasper when a new version is available</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-update" aria-labelledby="setting-general-auto-update-lbl" aria-describedby="setting-general-auto-update-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-check-update-lbl" data-i18n-text="settings.general.check_updates">Check for updates</div>
        <div class="settings-item-desc" id="setting-update-status" data-i18n-text="settings.general.check_updates_desc">Check for a newer version of Jasper.</div>
      </div>
      <div class="settings-item-control settings-item-control--row">
        <button class="settings-btn primary hidden" id="setting-install-update" data-i18n-text="updater.install_btn">Install &amp; restart</button>
        <button class="settings-btn" id="setting-check-update" data-i18n-text="settings.general.check_updates_btn" aria-labelledby="setting-general-check-update-lbl" aria-describedby="setting-update-status">Check for updates</button>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.general.lang_section">Language</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-lang-lbl" data-i18n-text="settings.general.lang_label">Language</div>
        <div class="settings-item-desc" id="setting-general-lang-desc" data-i18n-text="settings.general.lang_desc">Change the display language.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-locale" aria-labelledby="setting-general-lang-lbl" aria-describedby="setting-general-lang-desc">
          <option value="auto" data-i18n-text="settings.general.lang_system">System Default</option>
          <option value="en">English</option>
          <option value="es">Español</option>
          <option value="zh">中文</option>
          <option value="fr">Français</option>
          <option value="de">Deutsch</option>
          <option value="ja">日本語</option>
          <option value="ko">한국어</option>
          <option value="pt">Português</option>
          <option value="ru">Русский</option>
          <option value="it">Italiano</option>
          <option value="tr">Türkçe</option>
          <option value="pl">Polski</option>
          <option value="hi">हिन्दी</option>
          <option value="id">Bahasa Indonesia</option>
          <option value="vi">Tiếng Việt</option>
          <option value="nl">Nederlands</option>
        </select>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.general.datetime_section">Date &amp; time</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-date-format-lbl" data-i18n-text="settings.general.date_format">Date format</div>
        <div class="settings-item-desc" id="setting-general-date-format-desc" data-i18n-text="settings.general.date_format_desc">How date properties are displayed. Tokens: YYYY, MM, DD, MMM, MMMM, ddd, dddd. Stored values stay YYYY-MM-DD.</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="setting-date-format" maxlength="64" spellcheck="false" placeholder="YYYY-MM-DD" aria-labelledby="setting-general-date-format-lbl" aria-describedby="setting-general-date-format-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-first-day-lbl" data-i18n-text="settings.general.first_day">First day of week</div>
        <div class="settings-item-desc" id="setting-general-first-day-desc" data-i18n-text="settings.general.first_day_desc">First column of the calendar in the date picker.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-first-day" aria-labelledby="setting-general-first-day-lbl" aria-describedby="setting-general-first-day-desc">
          <option value="auto" data-i18n-text="settings.general.auto_locale">Automatic (from locale)</option>
          <option value="sunday" data-i18n-text="settings.general.day_sunday">Sunday</option>
          <option value="monday" data-i18n-text="settings.general.day_monday">Monday</option>
          <option value="saturday" data-i18n-text="settings.general.day_saturday">Saturday</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-time24-lbl" data-i18n-text="settings.general.time_24h">24-hour time</div>
        <div class="settings-item-desc" id="setting-general-time24-desc" data-i18n-text="settings.general.time_24h_desc">Show times as 13:00 instead of 1:00 PM.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-time-24h" aria-labelledby="setting-general-time24-lbl" aria-describedby="setting-general-time24-desc">
          <option value="auto" data-i18n-text="settings.general.auto_locale">Automatic (from locale)</option>
          <option value="on" data-i18n-text="settings.general.time_24h_on">On</option>
          <option value="off" data-i18n-text="settings.general.time_24h_off">Off</option>
        </select>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.general.advanced_section">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-autostart-lbl" data-i18n-text="settings.general.autostart">Launch on system startup</div>
        <div class="settings-item-desc" id="setting-autostart-desc" data-i18n-text="settings.general.autostart_desc">Open Jasper when you sign in to your computer.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-autostart" aria-labelledby="setting-autostart-lbl" aria-describedby="setting-autostart-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-cli-lbl" data-i18n-text="settings.general.cli">Command line interface (CLI)</div>
        <div class="settings-item-desc" id="setting-general-cli-desc" data-i18n-text="settings.general.cli_desc">Run a local socket so the <code>jasper</code> command can open files, search, and run commands in this instance.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-cli-enabled" aria-labelledby="setting-general-cli-lbl" aria-describedby="setting-general-cli-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-general-reg-cli-lbl" data-i18n-text="settings.general.register_cli">Register CLI on PATH</div>
        <div class="settings-item-desc" id="setting-general-reg-cli-desc" data-i18n-text="settings.general.register_cli_desc">Install a <code>jasper</code> launcher on your PATH (symlink on macOS/Linux) so it can be run from any terminal.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-register-cli" data-i18n-text="settings.general.register_btn" aria-labelledby="setting-general-reg-cli-lbl" aria-describedby="setting-general-reg-cli-desc">Register</button>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-default-app-lbl" data-i18n-text="settings.general.default_app">Default app</div>
        <div class="settings-item-desc" id="setting-default-app-desc" data-i18n-text="settings.general.default_app_desc">Open your notes in Jasper when you double-click them outside the app.</div>
        <div class="settings-item-desc" id="setting-default-app-status" role="status"></div>
        <div class="settings-item-desc" id="setting-default-app-hint"></div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-default-app" data-i18n-text="settings.general.default_app_btn" aria-describedby="setting-default-app-desc setting-default-app-status setting-default-app-hint">Make Jasper the default</button>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-obsidian-lbl" data-i18n-text="settings.general.obsidian">Import Obsidian settings</div>
        <div class="settings-item-desc" id="setting-obsidian-desc" data-i18n-text="settings.general.obsidian_desc">Copy settings, hotkeys and property types from this vault's .obsidian folder. Plugins and themes are not imported.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-import-obsidian" data-i18n-text="settings.general.obsidian_btn" aria-labelledby="setting-obsidian-lbl" aria-describedby="setting-obsidian-desc">Import</button>
      </div>
    </div>
  `;
