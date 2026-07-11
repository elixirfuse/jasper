/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui.js
   Settings modal and hotkeys settings panel rendering/capture logic.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Settings ─────────────────────────────────────────────
function openSettings() {
  state.settingsOpen = true;
  $('settings-modal').classList.remove('hidden');
  renderSettingsPanel(state.activeSettingsTab);
}

function closeSettings() {
  _cancelHotkeyCapture();
  state.settingsOpen = false;
  $('settings-modal').classList.add('hidden');
}

function renderSettingsPanel(tab) {
  // Cancel any in-flight hotkey rebind capture: its keydown listener is only
  // otherwise removed by pressing Escape/Backspace/a key inside the capture
  // itself, so switching tabs (or re-rendering this one) without doing so
  // would leave it attached to `document` and hijack the next keystroke.
  _cancelHotkeyCapture();
  const content = $('settings-content');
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
  if (tab === 'appearance') {
    _populateFontFamilySelect();
    if (typeof _initThemesControl === 'function') _initThemesControl();
  }
  // Plugin panels are dynamic: read enable-state from disk, sync checkboxes,
  // and persist toggles back through the API (TODO.md §11).
  if (tab === 'core-plugins') {
    _initCorePluginsPanel();
  }
  if (tab === 'community-plugins') {
    _initCommunityPluginsPanel();
  }
  translateDOMTree(content);
}

// Fetch the host OS's installed font families (api.listSystemFonts) and
// populate #font-family-select with them, keeping the "System default"
// placeholder option first. No-op outside the Tauri runtime (headless
// tests) or if the panel isn't showing (select missing) or the query fails
// — the dropdown then just shows the placeholder, same as before this
// existed. Family names are untrusted OS data on principle, so they go
// through the shared escaper (_escapeHtml, file_tree.js) before innerHTML.
async function _populateFontFamilySelect() {
  const select = $('font-family-select');
  if (!select || !window.__TAURI__) return;
  try {
    const families = await api.listSystemFonts();
    const options = families.map(
      f => `<option value="${_escapeHtml(f)}">${_escapeHtml(f)}</option>`
    );
    select.innerHTML = select.querySelector('option[value=""]').outerHTML + options.join('');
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
  select.value = (state.vaultConfig && state.vaultConfig.font_family) || '';
  select.onchange = () => {
    _applyFontFamily(select.value);
    _setVaultConfigKey('font_family', select.value);
  };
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

// Apply the active vault config (state.vaultConfig) into the rendered panel
// controls and the live CSS custom properties.  Safe to call before or after
// the panel is visible; missing controls are silently skipped. No-op when no
// vault is open (state.vaultConfig is null) — the panel then shows its static
// defaults.
function _applySettingsToPanel() {
  // ── Global flags (jasper.json) — always reflected, vault or no vault ──
  const s = state.settings;
  const cliBox = $('setting-cli-enabled');
  if (cliBox) cliBox.checked = !!(s && s.cli);
  const localeSelect = $('setting-locale');
  if (localeSelect) localeSelect.value = (s && s.locale) || 'auto';
  if (s) {
    const autoUp = $('setting-auto-update');
    if (autoUp) autoUp.checked = !s.update_disabled;
    const gpu = $('setting-gpu');
    if (gpu) gpu.checked = !s.disable_gpu;
    const frame = $('setting-frame');
    if (frame) frame.checked = s.frame !== 'custom';
    const schemeSelect = $('setting-color-scheme');
    if (schemeSelect) schemeSelect.value = s.theme || 'system';
  }

  // ── Per-vault config — only when a vault is open ──
  const c = state.vaultConfig;
  if (!c) return;

  // Accent color: update the color picker value if the panel is showing it.
  const colorInput = document.getElementById('accent-color-input');
  if (colorInput) colorInput.value = c.accent_color;

  // Font-size slider.
  const slider = $('font-size-slider');
  if (slider) slider.value = c.font_size;

  // Deleted-files mode select (EH-0009). Unknown/empty coerces to 'system'
  // (the Rust-side default), so the control never lands on a blank option.
  const delSelect = $('delete-mode-select');
  if (delSelect) {
    const mode = ['system', 'trash', 'permanent'].includes(c.delete_mode)
      ? c.delete_mode
      : 'system';
    delSelect.value = mode;
  }

  // Vim keymap checkbox (reflects the live toggle, not the JSON config).
  const vimBox = $('setting-vim-mode');
  if (vimBox) vimBox.checked = !!state.vimMode;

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

  // ── Files settings ──
  _reflectSelect('setting-default-file', c.default_file_mode);
  _reflectSelect('setting-note-location', c.default_note_location);
  _reflectSelect('setting-link-format', c.new_link_format);
  _reflectToggle('setting-auto-update-links', c.auto_update_links);
  _reflectToggle('setting-use-wikilinks', c.use_wikilinks);
  _reflectToggle('setting-confirm-delete', c.confirm_delete);

  // ── Appearance settings ──
  _reflectToggle('setting-inline-title', c.show_inline_title);
  _reflectToggle('setting-tab-title-bar', c.show_tab_title_bar);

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

// Apply stored settings to the document (CSS vars) — called once on startup
// so the app looks right before the settings panel is ever opened.
function applySettingsToDom(settings) {
  if (!settings) return;
  if (typeof settings.accent_color === 'string' && _HEX_COLOR_RE.test(settings.accent_color)) {
    document.documentElement.style.setProperty('--accent', settings.accent_color);
    document.documentElement.style.setProperty('--toggle-on', settings.accent_color);
  }
  const fontSize = Number(settings.font_size);
  if (Number.isFinite(fontSize) && fontSize >= 10 && fontSize <= 24) {
    document.documentElement.style.setProperty('--font-size', fontSize + 'px');
  }
  // Text font family (EH-0005): restore the saved choice on startup / vault
  // open. Absent or invalid reverts to the stylesheet's own font vars.
  _applyFontFamily(settings.font_family);

  // Theme + color scheme are GLOBAL (state.settings), not part of the per-vault
  // `settings` arg — but this runs on boot and every vault-open, so re-assert
  // them here too. Both read state.settings and no-op if it isn't ready yet.
  if (typeof applyTheme === 'function') applyTheme();
  if (typeof applyColorScheme === 'function') applyColorScheme();
}

// ── Hotkeys settings panel (EH-0016) ─────────────────────
// Render the live keybinding registry into #hotkeys-panel as a filterable list
// of rows. Each row shows the command label, its current chord(s) in display
// form, and a rebind button. Rebinding is handled by _bindHotkeysPanel. Called
// from renderSettingsPanel('hotkeys') and after a hot-reload / rebind.
function renderHotkeysPanel(filterText) {
  const panel = $('hotkeys-panel');
  if (!panel) return;
  const filter = (filterText || '').trim().toLowerCase();
  // Show every bindable command (the registry + any palette command without a
  // binding yet), so users can bind commands that aren't currently mapped.
  const seen = new Set();
  const rows = [];
  const pushRow = (id, label) => {
    if (seen.has(id)) return;
    seen.add(id);
    if (filter && !label.toLowerCase().includes(filter) && !id.toLowerCase().includes(filter)) return;
    const chords = (state.hotkeys && state.hotkeys[id]) || [];
    // `id`/`label` can come from an unknown command id in .jasper/hotkeys.json
    // (unknown ids pass through mergeHotkeys by design), and the chord display
    // string is derived from chord text that also isn't validated — none of
    // this is trusted, so it must be escaped before going into innerHTML.
    const safeId = _escapeHtml(id);
    const safeLabel = _escapeHtml(label);
    const display = chords.length
      ? _escapeHtml(chords.map(chordToDisplay).join(' / '))
      : `<span style="color:var(--text-faint);font-size:12px" data-i18n-text="settings.hotkeys.blank">${I18n.t("settings.hotkeys.blank")}</span>`;
    rows.push(`
      <div class="settings-item" style="min-height:36px;padding:6px 0" data-hk-cmd="${safeId}">
        <div class="settings-item-label">${safeLabel}</div>
        <div style="display:flex;align-items:center;gap:8px">
          <kbd class="hk-chord" style="background:var(--active-bg);border:1px solid var(--border);border-radius:3px;padding:2px 6px;font-size:11px;font-family:var(--font-mono)">${display}</kbd>
          <button class="hk-rebind-btn" data-hk-rebind="${safeId}" title="Rebind" data-i18n-title="settings.hotkeys.rebind_title" data-i18n-aria-label="settings.hotkeys.rebind_title" style="width:20px;height:20px;border-radius:50%;border:1px solid var(--border);color:var(--text-muted);font-size:14px;display:flex;align-items:center;justify-content:center">+</button>
          ${chords.length ? `<button class="hk-reset-btn" data-hk-reset="${safeId}" title="Reset to default" data-i18n-title="settings.hotkeys.reset_title" data-i18n-aria-label="settings.hotkeys.reset_title" style="width:20px;height:20px;border-radius:50%;border:1px solid var(--border);color:var(--text-muted);font-size:11px;display:flex;align-items:center;justify-content:center">↺</button>` : ''}
        </div>
      </div>`);
  };
  // Bound commands first (from the registry), then any palette commands not yet bound.
  if (state.hotkeys) {
    for (const id of Object.keys(state.hotkeys)) {
      const label = _hotkeyLabel(id) || id;
      pushRow(id, label);
    }
  }
  for (const c of COMMANDS) {
    if (c.id) {
      const label = _hotkeyLabel(c.id) || c.label;
      pushRow(c.id, label);
    }
  }
  panel.innerHTML = rows.length
    ? rows.join('')
    : `<div class="empty-state" style="padding:24px;text-align:center;color:var(--text-muted)" data-i18n-text="settings.hotkeys.no_matching">${I18n.t("settings.hotkeys.no_matching")}</div>`;
}

// Human label for a command id, falling back to the palette label if known.
function _hotkeyLabel(id) {
  const c = COMMANDS.find(c => c.id === id);
  if (!c) return '';
  const translatedLabel = I18n.t("commands." + id);
  return (translatedLabel && translatedLabel !== "commands." + id) ? translatedLabel : c.label;
}

// Wire the filter input, per-row rebind/reset buttons, and the global reset.
// Idempotent: uses delegated listeners on #hotkeys-panel so re-renders don't
// accumulate handlers. The capture-mode rebind listens for one keydown.
function _bindHotkeysPanel() {
  const filterInput = $('hotkeys-filter');
  if (filterInput && !filterInput.dataset.bound) {
    filterInput.dataset.bound = '1';
    filterInput.addEventListener('input', (e) => renderHotkeysPanel(e.target.value));
  }
  const resetAllBtn = $('hotkeys-reset-all');
  if (resetAllBtn && !resetAllBtn.dataset.bound) {
    resetAllBtn.dataset.bound = '1';
    resetAllBtn.addEventListener('click', () => {
      resetAllHotkeys();
      renderHotkeysPanel(filterInput ? filterInput.value : '');
    });
  }
  const panel = $('hotkeys-panel');
  if (!panel || panel.dataset.bound) return;
  panel.dataset.bound = '1';

  // Delegated clicks for per-row rebind / reset.
  panel.addEventListener('click', (e) => {
    const rebindBtn = e.target.closest('[data-hk-rebind]');
    if (rebindBtn) {
      _beginHotkeyCapture(rebindBtn.dataset.hkRebind);
      return;
    }
    const resetBtn = e.target.closest('[data-hk-reset]');
    if (resetBtn) {
      resetHotkey(resetBtn.dataset.hkReset);
      renderHotkeysPanel(filterInput ? filterInput.value : '');
    }
  });
}

// Teardown for an in-flight hotkey-capture listener, if any. Set by
// _beginHotkeyCapture, cleared here and by the handler's own completion
// paths. Exposed so closeSettings()/renderSettingsPanel() can cancel a
// capture that's dismissed by clicking away rather than a keypress — without
// this, the capture-phase document listener stays attached forever and
// hijacks (and silently rebinds onto) the very next keystroke anywhere.
let _hotkeyCaptureCancel = null;

function _cancelHotkeyCapture() {
  if (_hotkeyCaptureCancel) {
    _hotkeyCaptureCancel();
    _hotkeyCaptureCancel = null;
  }
}

// Enter key-capture mode for one command: replace its row's chord with a
// "Press keys…" affordance and capture the next keydown into a chord. Escape
// cancels; Backspace clears the binding.
function _beginHotkeyCapture(commandId) {
  _cancelHotkeyCapture(); // only one capture can be in flight at a time
  const panel = $('hotkeys-panel');
  if (!panel) return;
  // CSS.escape: commandId can be a hand-edited hotkeys.json id (mergeHotkeys
  // passes unknown ids through), so a quote/bracket would break the selector.
  const row = panel.querySelector(`[data-hk-cmd="${CSS.escape(commandId)}"]`);
  if (!row) return;
  const kbd = row.querySelector('.hk-chord');
  if (kbd) {
    kbd.textContent = 'Press keys…';
    kbd.style.color = 'var(--accent)';
  }
  // Focus the document so the next keydown is captured here, not in an input.
  document.body.focus();
  const handler = (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') {
      _cancelHotkeyCapture();
      renderHotkeysPanel($('hotkeys-filter') ? $('hotkeys-filter').value : '');
      return;
    }
    if (e.key === 'Backspace') {
      // Clear the binding entirely.
      setHotkey(commandId, []);
      _cancelHotkeyCapture();
      renderHotkeysPanel($('hotkeys-filter') ? $('hotkeys-filter').value : '');
      return;
    }
    const chord = eventToChord(e);
    if (!chord) return; // bare modifier — keep listening.
    setHotkey(commandId, [chord]);
    _cancelHotkeyCapture();
    renderHotkeysPanel($('hotkeys-filter') ? $('hotkeys-filter').value : '');
  };
  // Capture phase + true so this fires before any input-targeted handler.
  document.addEventListener('keydown', handler, true);
  _hotkeyCaptureCancel = () => document.removeEventListener('keydown', handler, true);
}

// ── Plugin enable-state panel init (TODO.md §11) ───────────────────────────

// Read core plugin states from disk, sync checkboxes, and wire change
// handlers so toggling a plugin persists the full map immediately. The
// static HTML's checked defaults are the Rust shipped defaults (so a
// first-open panel looks correct before the async call resolves).
async function _initCorePluginsPanel() {
  if (!window.__TAURI__) return; // headless test env — leave static defaults
  let states;
  try {
    states = await api.getCorePlugins();
  } catch (err) {
    console.warn('[settings] getCorePlugins failed, using shipped defaults', err);
    return;
  }
  const toggles = document.querySelectorAll('#settings-content input[data-plugin-id]');
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.checked = !!states[id];
    cb.addEventListener('change', () => {
      // Update the in-memory map and persist immediately (no debounce —
      // a toggle is an explicit user action, not a burst).
      states[id] = cb.checked;
      api.setCorePlugins(states).catch(err => {
        console.error('[settings] setCorePlugins failed', err);
      });
    });
  }
}

// Read community plugin enabled ids from disk, sync checkboxes, and wire
// change handlers so toggling a plugin persists the full enabled-ids list.
async function _initCommunityPluginsPanel() {
  const currentDesc = $('setting-community-current-desc');
  if (currentDesc) {
    currentDesc.textContent = I18n.t('settings.community_plugins.current_desc', { count: INSTALLED_PLUGIN_ENTRIES.length });
  }
  for (const entry of INSTALLED_PLUGIN_ENTRIES) {
    const verEl = document.getElementById(`setting-community-plugin-${entry.id}-ver`);
    if (verEl) {
      const verText = I18n.t('settings.community_plugins.version_label', { ver: entry.ver });
      const authorText = entry.author ? ' · ' + I18n.t('settings.community_plugins.by_author', { author: entry.author }) : '';
      verEl.textContent = verText + authorText;
    }
  }

  if (!window.__TAURI__) return; // headless test env — leave static defaults
  let enabledIds;
  try {
    enabledIds = await api.getCommunityPlugins();
  } catch (err) {
    console.warn('[settings] getCommunityPlugins failed, using static defaults', err);
    return;
  }
  const toggles = document.querySelectorAll('#settings-content input[data-plugin-id]');
  const enabledSet = new Set(enabledIds);
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.checked = enabledSet.has(id);
    cb.addEventListener('change', () => {
      if (cb.checked) {
        enabledSet.add(id);
        // Consent gate: enabling a community plugin records per-device trust
        // (jasper.json, keyed by vault id) so its main.js is permitted to load
        // on the next vault open. Without this, the enable-state in the synced
        // .jasper/community-plugins.json is set but _bootPlugins skips it as
        // untrusted — the toggle would appear to do nothing until the user
        // also trusts it. Recording trust here makes enable == trust, matching
        // Obsidian's "turn on a plugin = trust it for this device" UX.
        if (state.activeVaultId) {
          api.trustPlugin(state.activeVaultId, id).catch(err => {
            console.error('[settings] trustPlugin failed for', id, err);
          });
        }
      } else {
        enabledSet.delete(id);
      }
      api.setCommunityPlugins(Array.from(enabledSet)).catch(err => {
        console.error('[settings] setCommunityPlugins failed', err);
      });
    });
  }

  // "Restricted mode" — disable every community plugin and reload so none load
  // on the next boot. Matches the reset-all-hotkeys button's immediate-action
  // pattern (no separate confirm modal; the button label is the affordance).
  // Clearing the enabled-ids list is the real gate: _bootPlugins only attempts
  // plugins present in community-plugins.json, so an empty list disables all
  // regardless of the per-device trust store.
  const restrictedBtn = $('setting-community-restricted-btn');
  if (restrictedBtn && !restrictedBtn.dataset.bound) {
    restrictedBtn.dataset.bound = '1';
    restrictedBtn.addEventListener('click', async () => {
      try {
        await api.setCommunityPlugins([]);
        window.location.reload();
      } catch (err) {
        console.error('[settings] restricted mode failed', err);
      }
    });
  }
}
