/* ═══════════════════════════════════════════════════════
   JASPER UI — events_settings.js
   Settings change actions and CLI registration events.
   ═══════════════════════════════════════════════════════ */

'use strict';

function bindSettingsEvents() {
  // Settings search + keyboard navigation (settings_search.js).
  if (typeof bindSettingsSearch === 'function') bindSettingsSearch();

  // Live preview on 'input' for color picker and font-size slider (doesn't
  // spam disk persistence on every drag frame; 'change' persists below).
  document.addEventListener('input', e => {
    if (e.target.id === 'accent-color-input') {
      document.documentElement.style.setProperty('--accent', e.target.value);
      document.documentElement.style.setProperty('--toggle-on', e.target.value);
      if (typeof _syncCompatDerivedVars === 'function') _syncCompatDerivedVars(); // --accent-h/s/l follow the accent
      if (typeof _syncAccentSwatches === 'function') _syncAccentSwatches(e.target.value);
    }
    if (e.target.id === 'font-size-slider') {
      document.documentElement.style.setProperty('--font-size-editor', e.target.value + 'px');
      const readout = document.getElementById('font-size-value');
      if (readout) readout.textContent = e.target.value + 'px';
    }
    const pm = /^periodic-(daily|weekly|monthly|quarterly)-format$/.exec(e.target.id);
    if (pm && typeof _updatePeriodicFormatPreview === 'function') {
      _updatePeriodicFormatPreview(pm[1], e.target.value);
    }
  });

  // ── Appearance settings (color/font-size) — apply live + persist
  // Appearance is per-vault (EH-0015 §2): updates go to state.vaultConfig via
  // setVaultConfig (Rust memory) and are flushed to disk by a 1s debounced
  // saveVaultConfig. Live CSS vars are applied immediately.
  document.addEventListener('change', e => {
    // Match by id: plugin addColorPicker inputs also bubble 'change' here.
    if (e.target.id === 'accent-color-input') {
      document.documentElement.style.setProperty('--accent', e.target.value);
      document.documentElement.style.setProperty('--toggle-on', e.target.value);
      if (typeof _syncCompatDerivedVars === 'function') _syncCompatDerivedVars(); // --accent-h/s/l follow the accent
      if (typeof _syncAccentSwatches === 'function') _syncAccentSwatches(e.target.value);
      _setVaultConfigKey('accent_color', e.target.value);
    }
    if (e.target.id === 'font-size-slider') {
      document.documentElement.style.setProperty('--font-size-editor', e.target.value + 'px');
      const readout = document.getElementById('font-size-value');
      if (readout) readout.textContent = e.target.value + 'px';
      // font_size is stored as a number (matches Rust u32).
      _setVaultConfigKey('font_size', Number(e.target.value));
    }
    // Vim keymap toggle (EH-0010): reconfigure the live CM6 editor + persist.
    if (e.target.id === 'setting-vim-mode') {
      toggleVimMode(e.target.checked);
    }
    // Deleted-files mode (EH-0009): per-vault, persisted to app.json.
    if (e.target.id === 'delete-mode-select') {
      _setVaultConfigKey('delete_mode', e.target.value);
    }
    // Attachment routing: per-vault, persisted to app.json. The
    // paste/drop handlers read state.vaultConfig synchronously, so a change
    // here takes effect on the next paste without a reload. The subfolder row
    // is shown/hidden here too so the panel reacts instantly; the populate
    // side (_applySettingsToPanel) handles it on panel open.
    if (e.target.id === 'attachment-location-select') {
      _setVaultConfigKey('attachment_default_location', e.target.value);
      const subRow = document.getElementById('attachment-subfolder-row');
      if (subRow) subRow.style.display = e.target.value === 'subfolder' ? '' : 'none';
    }
    if (e.target.id === 'attachment-subfolder-input') {
      const v = e.target.value;
      // Defense in depth (finding #3): the backend containment guard
      // (resolve_in_vault) already refuses these, but reject a traversal /
      // absolute / backslash subfolder at input time so the value never reaches
      // the paste path and the user gets an immediate reason instead of a silent
      // OutsideVault on the next paste.
      const bad = /(^|[/\\])\.\.([/\\]|$)/.test(v) || v.startsWith('/') || v.includes('\\');
      if (bad) {
        e.target.setCustomValidity(I18n.t('settings.files.subfolder_invalid'));
        e.target.reportValidity();
      } else {
        e.target.setCustomValidity('');
        _setVaultConfigKey('attachment_subfolder_path', v);
      }
    }
    if (e.target.id === 'note-folder-input') {
      // Same input-time traversal guard as the attachment subfolder; the
      // backend (vault_config new_note_folder) re-validates on load.
      const v = e.target.value.trim().replace(/\/+$/, '');
      const bad = /(^|[/\\])\.\.([/\\]|$)/.test(v) || v.startsWith('/') || v.includes('\\');
      if (bad) {
        e.target.setCustomValidity(I18n.t('settings.files.subfolder_invalid'));
        e.target.reportValidity();
      } else {
        e.target.setCustomValidity('');
        _setVaultConfigKey('new_note_folder', v);
      }
    }
    if (e.target.id === 'setting-note-location') {
      const row = document.getElementById('note-folder-row');
      if (row) row.style.display = e.target.value === 'specific' ? '' : 'none';
    }
    if (e.target.id === 'attachment-format-input') {
      _setVaultConfigKey('attachment_file_format', e.target.value);
    }
    if (e.target.id === 'setting-autostart') {
      const box = e.target;
      api.setAutostart(box.checked).catch(err => {
        box.checked = !box.checked;
        showToast(I18n.t('settings.general.autostart_failed', { message: err.message || err.code || err }));
      });
    }
    // CLI enable toggle (EH-0006): spawn/stop the socket daemon on the backend.
    if (e.target.id === 'setting-cli-enabled') {
      if (state.settings) state.settings.cli = e.target.checked;
      api.setCliEnabled(e.target.checked).catch(err => {
        showToast(I18n.t('settings.general.cli_toggle_failed', { message: err.message || err.code || err }));
      });
    }
    // Locale select (L10n): save to state.settings.locale, persist, set attribute, and call translateDOMTree.
    if (e.target.id === 'setting-locale') {
      const nextLocale = e.target.value;
      if (!state.settings) state.settings = {};
      state.settings.locale = nextLocale;
      _persistSettings();
      I18n.ensureLocale(nextLocale).then(() => {
        if (state.settings && state.settings.locale !== nextLocale) return;
        translateDOMTree(document.body);
        if (typeof syncDefaultAppRow === 'function') syncDefaultAppRow();
        if (typeof syncPeriodicWeekStart === 'function') syncPeriodicWeekStart();
        if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
      });
    }
    // Date & time display prefs (global, jasper.json). Display-only: the
    // properties panel re-renders; stored frontmatter stays ISO. An invalid
    // format falls back to the default here and in Rust's sanitize().
    const DATETIME_KEYS = { 'setting-date-format': 'date_format', 'setting-first-day': 'first_day_of_week', 'setting-time-24h': 'time_24h' };
    if (DATETIME_KEYS[e.target.id]) {
      if (!state.settings) state.settings = {};
      let v = e.target.value;
      if (e.target.id === 'setting-date-format') {
        v = v.trim() && v.length <= DT_MAX_FORMAT_LEN && !/[\u0000-\u001f\u007f]/.test(v) ? v : DT_DEFAULT_FORMAT;
        e.target.value = v;
      }
      state.settings[DATETIME_KEYS[e.target.id]] = v;
      _persistSettings();
      if (typeof syncPeriodicWeekStart === 'function') syncPeriodicWeekStart();
      if (typeof renderPropertiesPanel === 'function' && state.workspace) {
        try { renderPropertiesPanel(); } catch (_) { /* no active leaf */ }
      }
      if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
    }
    // Global flags persisted to jasper.json via setSettings.
    // setting-auto-update gates the startup update check (core/updater.js);
    // setting-gpu is applied by config/gpu.rs on the next launch. See the doc
    // comments on GlobalConfig.update_disabled / disable_gpu (config/types.rs).
    if (e.target.id === 'setting-auto-update') {
      if (!state.settings) state.settings = {};
      state.settings.update_disabled = !e.target.checked;
      _persistSettings();
    }
    if (e.target.id === 'setting-gpu') {
      if (!state.settings) state.settings = {};
      state.settings.disable_gpu = !e.target.checked;
      _persistSettings();
      if (typeof showToast === 'function') showToast(I18n.t('settings.appearance.gpu_restart_notice'));
    }
    // Show ribbon toggle: per-vault, persisted to app.json.
    if (e.target.id === 'toggle-ribbon-setting') {
      _setVaultConfigKey('show_ribbon', e.target.checked);
      _applyLayoutFlags(state.vaultConfig || {});
    }

    // ── Per-vault editor / files / appearance settings (app.json) ──
    // Explicit mapping from control id to vault config key, since the frontend
    // id (kebab-case label shorthand) doesn't always match the backend key.
    const EDITOR_CONFIG_MAP = {
      'setting-always-focus-tabs': 'always_focus_new_tabs',
      'setting-default-view':      'default_view_mode',
      'setting-edit-mode':         'default_edit_mode',
      'setting-show-edit-status':  'show_edit_mode_status',
      'setting-readable-lines':    'readable_line_length',
      'setting-strict-breaks':     'strict_line_breaks',
      'setting-properties-display':'properties_display',
      'setting-fold-heading':      'fold_heading',
      'setting-fold-indent':       'fold_indent',
      'setting-line-numbers':      'show_line_numbers',
      'setting-indent-guides':     'show_indentation_guides',
      'setting-spellcheck':        'spellcheck',
      'setting-auto-pair':         'auto_pair_brackets',
      'setting-smart-lists':       'smart_indent_lists',
      'setting-paste-html':        'paste_html_to_markdown',
      'setting-indent-tabs':       'indent_with_tabs',
      'setting-rtl-content':       'rtl_content',
      'setting-reduce-motion':     'reduce_motion',
      'setting-default-file':      'default_file_mode',
      'setting-note-location':     'default_note_location',
      'setting-link-format':       'new_link_format',
      'setting-auto-update-links': 'auto_update_links',
      'setting-use-wikilinks':     'use_wikilinks',
      'setting-confirm-delete':    'confirm_delete',
      'setting-inline-title':      'show_inline_title',
      'setting-tab-title-bar':     'show_tab_title_bar',
      'template-folder-input':     'template_folder_location',
      'new-note-template-select':  'new_note_template',
    };
    if (e.target.id === 'excluded-files-input') {
      _setVaultConfigKey('excluded_files', e.target.value.split('\n').map(s => s.trim()).filter(Boolean));
    }
    const configKey = EDITOR_CONFIG_MAP[e.target.id];
    if (configKey) {
      _setVaultConfigKey(configKey, e.target.type === 'checkbox' ? e.target.checked : e.target.value);
      if (configKey === 'show_edit_mode_status' && typeof updateViewModeStatus === 'function') {
        updateViewModeStatus();
      }
      if (configKey === 'default_edit_mode' && typeof reapplyDefaultEditMode === 'function') {
        reapplyDefaultEditMode();
      }
      if (LAYOUT_FLAG_KEYS.includes(configKey)) {
        _applyLayoutFlags(state.vaultConfig || {});
      }
      if (configKey === 'reduce_motion') _applyReduceMotion(e.target.value);
      if (configKey === 'rtl_content') window._rerenderOpenReadingViews?.();
      if (configKey === 'properties_display' && typeof renderAllPropertiesPanels === 'function') {
        renderAllPropertiesPanels();
        // Live preview hides or shows the YAML by this setting: re-decorate.
        if (typeof applyEditorPrefs === 'function') applyEditorPrefs();
      }
      if (typeof EDITOR_PREF_KEYS !== 'undefined' && EDITOR_PREF_KEYS.includes(configKey)
          && typeof applyEditorPrefs === 'function') {
        applyEditorPrefs();
      }
    }
    const periodicMatch = /^periodic-(daily|weekly|monthly|quarterly)-(enabled|format|folder|template)$/.exec(e.target.id);
    if (periodicMatch) {
      const [, p, field] = periodicMatch;
      if (field === 'enabled') {
        _setVaultConfigKey(`periodic_${p}_enabled`, e.target.checked);
      } else if (field === 'format') {
        const err = typeof _updatePeriodicFormatPreview === 'function'
          ? _updatePeriodicFormatPreview(p, e.target.value)
          : (typeof validatePeriodicFormat === 'function' ? validatePeriodicFormat(e.target.value) : '');
        if (err) {
          e.target.setCustomValidity(err);
          e.target.reportValidity();
        } else {
          e.target.setCustomValidity('');
          _setVaultConfigKey(`periodic_${p}_format`, e.target.value.trim());
        }
      } else if (field === 'folder') {
        const v = e.target.value;
        const bad = /(^|[/\\])\.\.([/\\]|$)/.test(v) || v.startsWith('/') || v.includes('\\');
        if (bad) {
          e.target.setCustomValidity(I18n.t('settings.periodic.folder_invalid'));
          e.target.reportValidity();
        } else {
          e.target.setCustomValidity('');
          _setVaultConfigKey(`periodic_${p}_folder`, v.trim().replace(/^\/+|\/+$/g, ''));
        }
      } else if (field === 'template') {
        _setVaultConfigKey(`periodic_${p}_template`, e.target.value);
      }
      if (typeof refreshSidebarViews === 'function') refreshSidebarViews();
    }
    // Base color scheme: global setting (light/dark/system), not per-vault.
    if (e.target.id === 'setting-color-scheme') {
      if (!state.settings) state.settings = {};
      state.settings.theme = e.target.value;
      _persistSettings();
      if (typeof applyColorScheme === 'function') applyColorScheme();
    }
  });

  // ── Accent swatches & reading font presets (Appearance) ──
  document.addEventListener('click', e => {
    const swatch = e.target.closest('.accent-swatch-btn[data-accent-swatch]');
    if (swatch) {
      const hex = swatch.dataset.accentSwatch;
      document.documentElement.style.setProperty('--accent', hex);
      document.documentElement.style.setProperty('--toggle-on', hex);
      if (typeof _syncCompatDerivedVars === 'function') _syncCompatDerivedVars(); // --accent-h/s/l follow the accent
      const colorInput = document.getElementById('accent-color-input');
      if (colorInput) colorInput.value = hex;
      if (typeof _syncAccentSwatches === 'function') _syncAccentSwatches(hex);
      _setVaultConfigKey('accent_color', hex);
      return;
    }
    const presetBtn = e.target.closest('.reading-preset-btn[data-reading-preset]');
    if (presetBtn) {
      const preset = presetBtn.dataset.readingPreset;
      if (typeof _applyReadingPreset === 'function') _applyReadingPreset(preset);
      if (typeof _syncReadingPresets === 'function') _syncReadingPresets(preset);
      _setVaultConfigKey('reading_font_preset', preset);
      // Clear custom font_family override so the chosen preset takes effect.
      // Check the saved value: the select shows "" when the saved family isn't
      // installed on this device, yet the override still applies.
      const ffSelect = document.getElementById('font-family-select');
      if ((state.vaultConfig && state.vaultConfig.font_family) || (ffSelect && ffSelect.value)) {
        if (ffSelect) ffSelect.value = '';
        if (typeof _applyFontFamily === 'function') _applyFontFamily('');
        _setVaultConfigKey('font_family', '');
      }
      return;
    }
    if (e.target.closest('#setting-check-update')) {
      if (typeof manualCheckForUpdate === 'function') manualCheckForUpdate();
      return;
    }
    if (e.target.closest('#setting-install-update')) {
      if (typeof openPendingUpdateDialog === 'function') openPendingUpdateDialog();
      return;
    }
    if (e.target.closest('#setting-default-app')) {
      makeJasperDefault();
      return;
    }
    if (e.target.closest('#setting-import-obsidian')) {
      importObsidianSettings();
      return;
    }
    const btn = e.target.closest('#setting-register-cli');
    if (!btn) return;
    btn.disabled = true;
    api.registerCli()
      .then(path => showToast(I18n.t('settings.general.cli_registered', { path })))
      .catch(err => showToast(I18n.t('settings.general.register_cli_failed', { message: err.message || err.code || err })))
      .finally(() => { btn.disabled = false; });
  });
}
