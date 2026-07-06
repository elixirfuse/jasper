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
  translateDOMTree(content);
}

// Apply the active vault config (state.vaultConfig) into the rendered panel
// controls and the live CSS custom properties.  Safe to call before or after
// the panel is visible; missing controls are silently skipped. No-op when no
// vault is open (state.vaultConfig is null) — the panel then shows its static
// defaults.
function _applySettingsToPanel() {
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

  // CLI enable checkbox (EH-0006): reflects state.settings.cli.
  const cliBox = $('setting-cli-enabled');
  if (cliBox) cliBox.checked = !!(state.settings && state.settings.cli);

  // Locale select: reflects state.settings.locale.
  const localeSelect = $('setting-locale');
  if (localeSelect) {
    localeSelect.value = (state.settings && state.settings.locale) || 'auto';
  }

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
}

// Strict #rgb/#rrggbb check — settings.accent_color comes from a per-vault
// JSON config file that could be hand-edited or synced from elsewhere, and
// this value flows into a CSS custom property consumed by `background`,
// which accepts url(...): an unchecked value is a way to make the webview
// fire an outbound request just by opening a vault.
const _HEX_COLOR_RE = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;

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
      : '<span style="color:var(--text-faint);font-size:12px">Blank</span>';
    rows.push(`
      <div class="settings-item" style="min-height:36px;padding:6px 0" data-hk-cmd="${safeId}">
        <div class="settings-item-label">${safeLabel}</div>
        <div style="display:flex;align-items:center;gap:8px">
          <kbd class="hk-chord" style="background:var(--active-bg);border:1px solid var(--border);border-radius:3px;padding:2px 6px;font-size:11px;font-family:var(--font-mono)">${display}</kbd>
          <button class="hk-rebind-btn" data-hk-rebind="${safeId}" title="Rebind" style="width:20px;height:20px;border-radius:50%;border:1px solid var(--border);color:var(--text-muted);font-size:14px;display:flex;align-items:center;justify-content:center">+</button>
          ${chords.length ? `<button class="hk-reset-btn" data-hk-reset="${safeId}" title="Reset to default" style="width:20px;height:20px;border-radius:50%;border:1px solid var(--border);color:var(--text-muted);font-size:11px;display:flex;align-items:center;justify-content:center">↺</button>` : ''}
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
    if (c.id) pushRow(c.id, c.label);
  }
  panel.innerHTML = rows.length
    ? rows.join('')
    : `<div class="empty-state" style="padding:24px;text-align:center;color:var(--text-muted)">No matching hotkeys</div>`;
}

// Human label for a command id, falling back to the palette label if known.
function _hotkeyLabel(id) {
  const c = COMMANDS.find(c => c.id === id);
  return c ? c.label : '';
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
