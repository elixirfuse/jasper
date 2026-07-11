/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui_hotkeys.js
   Hotkeys settings panel rendering and capture logic.
   ═══════════════════════════════════════════════════════ */

'use strict';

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
