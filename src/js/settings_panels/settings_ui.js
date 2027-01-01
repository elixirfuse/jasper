/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui.js
   Settings modal rendering and appearance panels orchestration.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Settings ─────────────────────────────────────────────
function openSettings(tabId) {
  if (typeof tabId === 'string' && tabId) {
    state.activeSettingsTab = tabId;
  }
  state.settingsOpen = true;
  $('settings-modal').classList.remove('hidden');
  // A fresh open always starts in the normal panel view (settings_search.js);
  // selectSettingsTab also re-syncs the nav highlight, which used to go stale
  // when openSettings(tabId) targeted a tab other than the last clicked one.
  if (typeof _resetSettingsSearchInput === 'function') _resetSettingsSearchInput();
  selectSettingsTab(state.activeSettingsTab);
  // Focus search so Cmd/Ctrl+F is not even needed and arrow keys work at once.
  const search = $('settings-search');
  if (search) search.focus();
}

// Plugin tabs get their own sidebar entries, keyed `plugin:<id>` so a plugin
// named like a built-in panel ("editor") cannot shadow it.
let _shownPluginTab = null;

function _pluginSettingTabs() {
  return window.__pluginApp?.setting?._tabs || [];
}

function _renderPluginNav() {
  const list = $('settings-plugin-tabs');
  if (!list) return;
  list.replaceChildren(..._pluginSettingTabs().map(t => {
    const b = document.createElement('button');
    b.type = 'button';
    b.className = 'settings-nav-item';
    b.dataset.tab = `plugin:${t.id}`;
    b.setAttribute('role', 'tab');
    b.textContent = t.name;
    return b;
  }));
  const empty = !list.childElementCount;
  list.classList.toggle('hidden', empty);
  $('settings-plugins-title')?.classList.toggle('hidden', empty);
}

function _hidePluginSettingTab() {
  const tab = _shownPluginTab;
  _shownPluginTab = null;
  try { tab?._hide?.(); } catch (err) { console.error('[settings] plugin SettingTab.hide() threw:', err); }
}

// Activate a settings tab: nav highlight + aria-selected, state, and render.
// Shared by the nav click handler (events.js), openSettings, keyboard arrow
// navigation and search-result "jump" (settings_search.js).
function selectSettingsTab(tab) {
  _renderPluginNav();
  $$('.settings-nav-item').forEach(b => {
    const on = b.dataset.tab === tab;
    b.classList.toggle('active', on);
    b.setAttribute('aria-selected', on ? 'true' : 'false');
  });
  state.activeSettingsTab = tab;
  renderSettingsPanel(tab);
}

function closeSettings() {
  _cancelHotkeyCapture();
  _hidePluginSettingTab();
  state.settingsOpen = false;
  $('settings-modal').classList.add('hidden');
}

function renderSettingsPanel(tab) {
  // Cancel any in-flight hotkey rebind capture: its keydown listener is only
  // otherwise removed by pressing Escape/Backspace/a key inside the capture
  // itself, so switching tabs (or re-rendering this one) without doing so
  // would leave it attached to `document` and hijack the next keystroke.
  _cancelHotkeyCapture();
  _hidePluginSettingTab();
  const content = $('settings-content');
  if (typeof tab === 'string' && tab.startsWith('core-plugin:') && typeof renderCorePluginOptionsPanel === 'function') {
    if (renderCorePluginOptionsPanel(tab.slice('core-plugin:'.length), content)) return;
  }
  const pluginId = String(tab).startsWith('plugin:') ? tab.slice(7) : null;
  const pluginTab = pluginId ? _pluginSettingTabs().find(t => t.id === pluginId) : null;
  if (pluginTab) {
    content.replaceChildren(pluginTab.containerEl);
    _shownPluginTab = pluginTab;
    try {
      if (pluginTab._show) pluginTab._show();
      else pluginTab.display();
    } catch (err) {
      console.error('[settings] plugin SettingTab.display() threw:', err);
    }
    return;
  }
  content.innerHTML = SETTINGS_PANELS[tab] || `<div class="empty-state">Panel not yet implemented</div>`;
  // Reflect stored settings into the freshly-rendered controls.
  _applySettingsToPanel();
  // The Hotkeys panel is dynamic (bound to the live registry); render its rows.
  if (tab === 'hotkeys') {
    renderHotkeysPanel();
    _bindHotkeysPanel();
  }
  // Appearance panel's font-family dropdown is populated from the real list
  // of OS-installed fonts (EH-0005), fetched async so it never blocks the
  // panel from opening.
  if (tab === 'files' && typeof _initFileRecoverySettings === 'function') _initFileRecoverySettings();
  if (tab === 'periodic-notes' && typeof _populatePeriodicTemplateSelects === 'function') {
    _populatePeriodicTemplateSelects(state.vaultConfig);
  }
  if (tab === 'appearance') {
    _populateFontFamilySelect();
    if (typeof _initThemesControl === 'function') _initThemesControl();
    if (typeof _initSnippetsControl === 'function') _initSnippetsControl();
  }
  // Plugin panels are dynamic: read enable-state from disk, sync checkboxes,
  // and persist toggles back through the API (TODO.md §11).
  if (tab === 'core-plugins') {
    _initCorePluginsPanel();
  }
  if (tab === 'community-plugins') {
    _initCommunityPluginsPanel();
  }
  if (tab === 'keychain' && typeof _initKeychainPanel === 'function') _initKeychainPanel();
  if (tab === 'sync' && typeof _initSyncPanel === 'function') _initSyncPanel();
  translateDOMTree(content);
}

// Fetch the host OS's installed font families (api.listSystemFonts) and
// populate #font-family-select with them, keeping the "System default"
// placeholder option first. No-op outside the Tauri runtime (headless
// tests) or if the panel isn't showing (select missing) or the query fails
// — the dropdown then just shows the placeholder, same as before this
// existed. Family names are untrusted OS data on principle, so they go
// through the shared escaper (_escapeHtml, file_tree.js) before innerHTML.
// The three font slots: select id -> vault config key and applier.
const _FONT_SLOTS = [
  { id: 'font-family-select', key: 'font_family', apply: v => _applyFontFamily(v) },
  { id: 'interface-font-select', key: 'interface_font', apply: v => _applyFontVar('--font-ui', v) },
  { id: 'monospace-font-select', key: 'monospace_font', apply: v => _applyFontVar('--font-mono', v) },
];

async function _populateFontFamilySelect() {
  const slots = _FONT_SLOTS.filter(slot => $(slot.id));
  if (!slots.length || !window.__TAURI__) return;
  try {
    const families = await api.listSystemFonts();
    const options = families.map(
      f => `<option value="${_escapeHtml(f)}">${_escapeHtml(f)}</option>`
    ).join('');
    slots.forEach(slot => {
      const select = $(slot.id);
      if (!select) return; // panel switched while listing fonts
      select.innerHTML = select.querySelector('option[value=""]').outerHTML + options;
    });
  } catch (err) {
    console.warn('[settings] listSystemFonts failed:', err);
  }
  // Reflect the stored choice into the control (if that family is installed;
  // a family synced from another machine may not be, in which case the select
  // stays on "System default" while applySettingsToDom still applies the
  // stored value on load — a benign display-only mismatch), and wire live
  // apply + debounced persist through the SAME per-vault config path every
  // other appearance control uses (_setVaultConfigKey -> setVaultConfig +
  // debounced saveVaultConfig). `onchange =` (not addEventListener) keeps this
  // idempotent across panel re-opens instead of stacking duplicate handlers.
  slots.forEach(slot => {
    const select = $(slot.id);
    if (!select) return; // panel switched while listing fonts
    select.value = (state.vaultConfig && state.vaultConfig[slot.key]) || '';
    select.onchange = () => {
      slot.apply(select.value);
      _setVaultConfigKey(slot.key, select.value);
    };
  });
}

// Override a font stack variable, or drop the override for an empty/invalid name.
function _applyFontVar(name, value) {
  const root = document.documentElement;
  if (typeof value === 'string' && _FONT_FAMILY_RE.test(value)) {
    root.style.setProperty(name, '"' + value.replace(/"/g, '\\"') + '"');
  } else {
    root.style.removeProperty(name);
  }
}

// 'auto' (default) follows the OS preference through CSS alone.
function _applyReduceMotion(value) {
  const root = document.documentElement;
  if (value === 'on' || value === 'off') root.dataset.reduceMotion = value;
  else delete root.dataset.reduceMotion;
}

// Font-family names arrive from a per-vault JSON config that may be synced or
// hand-edited, and the value flows into a CSS custom property consumed by
// `font-family: var(...)`. Restrict to Unicode letters/numbers plus the safe
// punctuation/space real family names use, so a hostile value can't smuggle
// CSS-breaking tokens — same defensive stance as accent_color's hex check.
// ASCII-only was wrong: listSystemFonts legitimately returns CJK/Cyrillic/
// Arabic/accented-Latin family names. Anything else is treated as "System
// default". The `u` flag is required for \p{L}/\p{N}.
const _FONT_FAMILY_RE = /^[\p{L}\p{N} _.\-()'"]{1,100}$/u;

// Apply a chosen text font family to both the editor (`--font-text`,
// cm-editor.js) and the reading view (`--font-editor`, layout.css), or clear
// both back to the stylesheet defaults when the value is empty/invalid
// ("System default"). Shared by the live change handler and applySettingsToDom
// (startup / vault-open restore).
function _applyFontFamily(value) {
  const root = document.documentElement;
  if (typeof value === 'string' && _FONT_FAMILY_RE.test(value)) {
    // Quote the name so a multi-word family is a single CSS string token. The
    // regex permits `"` in the value, so escape any embedded quote before
    // wrapping (CSS string escape `\"`) — a name can't break out of the quotes.
    const css = '"' + value.replace(/"/g, '\\"') + '"';
    root.style.setProperty('--font-text', css);
    root.style.setProperty('--font-editor', css);
  } else {
    root.style.removeProperty('--font-text');
    root.style.removeProperty('--font-editor');
  }
}

function _applyReadingPreset(preset) {
  const valid = ['sans', 'serif', 'mono'].includes(preset) ? preset : 'sans';
  if (valid === 'sans') {
    document.documentElement.removeAttribute('data-reading-font');
  } else {
    document.documentElement.dataset.readingFont = valid;
  }
}

function _syncAccentSwatches(accentHex) {
  const target = String(accentHex || '').toLowerCase();
  document.querySelectorAll('.accent-swatch-btn[data-accent-swatch]').forEach(btn => {
    const active = btn.dataset.accentSwatch.toLowerCase() === target;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  });
}

function _syncReadingPresets(preset) {
  const target = ['sans', 'serif', 'mono'].includes(preset) ? preset : 'sans';
  document.querySelectorAll('.reading-preset-btn[data-reading-preset]').forEach(btn => {
    const active = btn.dataset.readingPreset === target;
    btn.classList.toggle('active', active);
    btn.setAttribute('aria-pressed', active ? 'true' : 'false');
  });
}

// Apply the active vault config (state.vaultConfig) into the rendered panel
// controls and the live CSS custom properties.  Safe to call before or after
// the panel is visible; missing controls are silently skipped. No-op when no
// vault is open (state.vaultConfig is null) — the panel then shows its static
// defaults.
function _applySettingsToPanel() {
  // ── Global flags (jasper.json) — always reflected, vault or no vault ──
  const s = state.settings;
  // App version comes from tauri.conf.json at runtime; a hardcoded literal
  // goes stale on every release. Jasper ships one binary, so the installer
  // version is the same value.
  const appApi = window.__TAURI__ && window.__TAURI__.app;
  if (appApi && typeof appApi.getVersion === 'function') {
    appApi.getVersion().then(v => {
      document.querySelectorAll('[data-app-version]').forEach(el => { el.textContent = v; });
    }).catch(err => console.warn('[settings] getVersion failed:', err));
  }
  const cliBox = $('setting-cli-enabled');
  if (cliBox) cliBox.checked = !!(s && s.cli);
  const startupBox = $('setting-autostart');
  if (startupBox && window.__TAURI__ && typeof api.getAutostart === 'function') {
    api.getAutostart().then(on => { startupBox.checked = on === true; })
      .catch(err => console.warn('[settings] getAutostart failed:', err));
  }
  if (typeof syncDefaultAppRow === 'function') syncDefaultAppRow();
  const localeSelect = $('setting-locale');
  if (localeSelect) localeSelect.value = (s && s.locale) || 'auto';
  // Date & time prefs (global). Empty/absent -> the Rust defaults.
  const dateFmt = $('setting-date-format');
  if (dateFmt) dateFmt.value = (s && s.date_format) || 'YYYY-MM-DD';
  const firstDay = $('setting-first-day');
  if (firstDay) firstDay.value = (s && s.first_day_of_week) || 'auto';
  const time24 = $('setting-time-24h');
  if (time24) time24.value = (s && s.time_24h) || 'auto';
  if (s) {
    const autoUp = $('setting-auto-update');
    if (autoUp) autoUp.checked = !s.update_disabled;
    const gpu = $('setting-gpu');
    if (gpu) gpu.checked = !s.disable_gpu;
    const schemeSelect = $('setting-color-scheme');
    if (schemeSelect) schemeSelect.value = s.theme || 'system';
  }
  if (typeof syncUpdateSettingsUi === 'function') syncUpdateSettingsUi();

  // Vim keymap checkbox: per-device (localStorage), so reflect it even with no vault.
  const vimBox = $('setting-vim-mode');
  if (vimBox) vimBox.checked = !!state.vimMode;

  // ── Per-vault config — only when a vault is open ──
  const c = state.vaultConfig;
  if (!c) return;

  // Accent color: update the color picker value and swatch indicator.
  const colorInput = document.getElementById('accent-color-input');
  if (colorInput) colorInput.value = c.accent_color;
  _syncAccentSwatches(c.accent_color);

  // Reading font preset segmented control.
  _syncReadingPresets(c.reading_font_preset || 'sans');

  // Font-size slider + numeric readout.
  const slider = $('font-size-slider');
  if (slider) slider.value = c.font_size;
  const readout = $('font-size-value');
  if (readout) readout.textContent = (c.font_size || 16) + 'px';

  // Deleted-files mode select (EH-0009). Unknown/empty coerces to 'system'
  // (the Rust-side default), so the control never lands on a blank option.
  const delSelect = $('delete-mode-select');
  if (delSelect) {
    const mode = ['system', 'trash', 'permanent'].includes(c.delete_mode)
      ? c.delete_mode
      : 'system';
    delSelect.value = mode;
  }

  // Show ribbon (per-vault, stored in app.json).
  const ribbon = $('toggle-ribbon-setting');
  if (ribbon) ribbon.checked = c.show_ribbon !== false;

  // ── Editor settings ──
  _reflectToggle('setting-always-focus-tabs', c.always_focus_new_tabs);
  _reflectSelect('setting-default-view', c.default_view_mode);
  _reflectSelect('setting-edit-mode', c.default_edit_mode);
  _reflectToggle('setting-show-edit-status', c.show_edit_mode_status);
  _reflectToggle('setting-readable-lines', c.readable_line_length);
  _reflectToggle('setting-strict-breaks', c.strict_line_breaks);
  _reflectSelect('setting-properties-display', c.properties_display);
  _reflectToggle('setting-fold-heading', c.fold_heading);
  _reflectToggle('setting-fold-indent', c.fold_indent);
  _reflectToggle('setting-line-numbers', c.show_line_numbers);
  _reflectToggle('setting-indent-guides', c.show_indentation_guides);
  _reflectToggle('setting-spellcheck', c.spellcheck);
  _reflectToggle('setting-auto-pair', c.auto_pair_brackets);
  _reflectToggle('setting-smart-lists', c.smart_indent_lists);
  _reflectToggle('setting-paste-html', c.paste_html_to_markdown);
  _reflectToggle('setting-indent-tabs', c.indent_with_tabs === true);
  _reflectToggle('setting-rtl-content', c.rtl_content === true);
  _reflectSelect('setting-reduce-motion', c.reduce_motion || 'auto');
  const excluded = document.getElementById('excluded-files-input');
  if (excluded) excluded.value = Array.isArray(c.excluded_files) ? c.excluded_files.join('\n') : '';

  // ── Files settings ──
  _reflectSelect('setting-default-file', c.default_file_mode);
  _reflectSelect('setting-note-location', c.default_note_location);
  const noteFolder = document.getElementById('note-folder-input');
  if (noteFolder) noteFolder.value = typeof c.new_note_folder === 'string' ? c.new_note_folder : '';
  const noteFolderRow = document.getElementById('note-folder-row');
  if (noteFolderRow) noteFolderRow.style.display = c.default_note_location === 'specific' ? '' : 'none';
  _reflectSelect('setting-link-format', c.new_link_format);
  _reflectToggle('setting-auto-update-links', c.auto_update_links);
  _reflectToggle('setting-use-wikilinks', c.use_wikilinks);
  _reflectToggle('setting-confirm-delete', c.confirm_delete);

  // ── Appearance settings ──
  _reflectToggle('setting-inline-title', c.show_inline_title);
  _reflectToggle('setting-tab-title-bar', c.show_tab_title_bar);
  _reflectToggle('setting-rtl-interface', c.rtl_interface === true);

  // Attachment routing. Unknown/empty location coerces to
  // 'vault' (the Rust-side default), so the control never lands on a blank
  // option — same defensive pattern as delete-mode-select above.
  const locSelect = $('attachment-location-select');
  if (locSelect) {
    const loc = ['vault', 'current', 'subfolder'].includes(c.attachment_default_location)
      ? c.attachment_default_location
      : 'vault';
    locSelect.value = loc;
  }
  const subInput = $('attachment-subfolder-input');
  if (subInput) subInput.value = c.attachment_subfolder_path || 'attachments';
  const fmtInput = $('attachment-format-input');
  if (fmtInput) fmtInput.value = c.attachment_file_format || 'Pasted-${date}.png';
  // Show the subfolder row only when location is 'subfolder'. Done after the
  // select is populated so the visibility matches the resolved value.
  const subRow = $('attachment-subfolder-row');
  if (subRow) subRow.style.display = (locSelect && locSelect.value === 'subfolder') ? '' : 'none';

  // Template folder location
  const templateFolderInput = $('template-folder-input');
  if (templateFolderInput) templateFolderInput.value = c.template_folder_location || '';
  // Default template for new notes: options are async (template folder scan).
  if (typeof _populateNewNoteTemplateSelect === 'function') {
    _populateNewNoteTemplateSelect(typeof c.new_note_template === 'string' ? c.new_note_template : '');
  }
  // Periodic notes (daily, weekly, monthly, quarterly).
  if (typeof _applyPeriodicSettingsToPanel === 'function') {
    _applyPeriodicSettingsToPanel(c);
  }
}

// Strict #rgb/#rrggbb check — settings.accent_color comes from a per-vault
// JSON config file that could be hand-edited or synced from elsewhere, and
// this value flows into a CSS custom property consumed by `background`,
// which accepts url(...): an unchecked value is a way to make the webview
// fire an outbound request just by opening a vault.
const _HEX_COLOR_RE = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;

// Reflect a vault-config boolean into a checkbox control. Defaults to false.
function _reflectToggle(id, value) {
  const el = document.getElementById(id);
  if (el) el.checked = value === true;
}

// Reflect a vault-config string into a select control (matched by value attribute).
function _reflectSelect(id, value) {
  const el = document.getElementById(id);
  if (el && typeof value === 'string') el.value = value;
}

// Boolean vault settings that are pure CSS switches, mirrored as data-*
// attributes on <html> (rules in layout.css). Absent key = Rust default.
//   readable_line_length (default on)  -> data-readable-lines="off" when off
//   strict_line_breaks   (default off) -> data-strict-breaks="on" when on
//   show_ribbon          (default on)  -> data-ribbon="off" when off
//   show_inline_title    (default on)  -> data-inline-title="off" when off
//   show_tab_title_bar   (default on)  -> data-tab-header="off" when off
// Jasper folded Obsidian's per-tab view header into the tab strip, so
// show_tab_title_bar drives the strip's view-action buttons (.tab-actions);
// the legacy .tab-title-bar row stays hidden regardless.
const LAYOUT_FLAG_KEYS = [
  'readable_line_length', 'strict_line_breaks', 'show_ribbon',
  'show_inline_title', 'show_tab_title_bar',
];
function _applyLayoutFlags(settings) {
  const root = document.documentElement;
  const set = (attr, on) => { if (on) root.setAttribute(attr, on); else root.removeAttribute(attr); };
  set('data-readable-lines', settings.readable_line_length === false ? 'off' : null);
  set('data-strict-breaks', settings.strict_line_breaks === true ? 'on' : null);
  set('data-ribbon', settings.show_ribbon === false ? 'off' : null);
  set('data-inline-title', settings.show_inline_title === false ? 'off' : null);
  set('data-tab-header', settings.show_tab_title_bar === false ? 'off' : null);
}

// Apply stored settings to the document (CSS vars) — called once on startup
// so the app looks right before the settings panel is ever opened.
function applySettingsToDom(settings) {
  if (!settings) return;
  if (typeof settings.accent_color === 'string' && _HEX_COLOR_RE.test(settings.accent_color)) {
    document.documentElement.style.setProperty('--accent', settings.accent_color);
    document.documentElement.style.setProperty('--toggle-on', settings.accent_color);
    if (typeof _syncCompatDerivedVars === 'function') _syncCompatDerivedVars(); // --accent-h/s/l follow the accent
  }
  const fontSize = Number(settings.font_size);
  // Same 8..=72 range vault_config.rs validates (Mod+=/Mod+- can go past the
  // slider's 10..24).
  if (Number.isFinite(fontSize) && fontSize >= 8 && fontSize <= 72) {
    document.documentElement.style.setProperty('--font-size-editor', fontSize + 'px');
  }
  _applyReadingPreset(settings.reading_font_preset);
  // Text font family (EH-0005): restore the saved choice on startup / vault
  // open. Absent or invalid reverts to the stylesheet's own font vars.
  _applyFontFamily(settings.font_family);
  _applyFontVar('--font-ui', settings.interface_font);
  _applyFontVar('--font-mono', settings.monospace_font);
  _applyReduceMotion(settings.reduce_motion);
  if (typeof applyRibbonLayout === 'function') applyRibbonLayout(settings);
  // Interface direction (Settings > Interface > Right-to-left interface).
  if (typeof applyInterfaceDirection === 'function') applyInterfaceDirection(settings);
  _applyLayoutFlags(settings);

  // Theme + color scheme are GLOBAL (state.settings), not part of the per-vault
  // `settings` arg — but this runs on boot and every vault-open, so re-assert
  // them here too. Both read state.settings and no-op if it isn't ready yet.
  if (typeof applyTheme === 'function') applyTheme();
  if (typeof applyColorScheme === 'function') applyColorScheme();
}
