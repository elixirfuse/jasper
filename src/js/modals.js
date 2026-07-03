/* ═══════════════════════════════════════════════════════
   JASPER UI — modals.js
   Settings modal, quick switcher, command palette, new note
   dialog, toast, context menu, tooltips.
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
    const safeId = _escHtml(id);
    const safeLabel = _escHtml(label);
    const display = chords.length
      ? _escHtml(chords.map(chordToDisplay).join(' / '))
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
  const row = panel.querySelector(`[data-hk-cmd="${commandId}"]`);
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

// ── Quick Switcher ────────────────────────────────────────
function openQuickSwitcher() {
  $('quick-switcher-modal').classList.remove('hidden');
  const input = $('qs-input');
  input.value = '';
  renderQuickSwitcherResults('');
  setTimeout(() => input.focus(), 50);
}

function closeQuickSwitcher() {
  $('quick-switcher-modal').classList.add('hidden');
}

function renderQuickSwitcherResults(query) {
  const results = $('qs-results');
  const files = VAULT.filter(f => f.type === 'file');
  const filtered = query
    ? files.filter(f => f.name.toLowerCase().includes(query.toLowerCase()))
    : files;

  if (!filtered.length) {
    results.innerHTML = `<div class="qs-item" style="color:var(--text-muted)">No matching files</div>`;
    return;
  }

  results.innerHTML = filtered.map((f, i) => {
    const name = f.name.replace('.md','').replace('.canvas','');
    const icon = f.name.endsWith('.canvas')
      ? `<svg viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
      : `<svg viewBox="0 0 24 24" width="14" height="14"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
    return `<div class="qs-item${i === 0 ? ' selected' : ''}" data-file="${_escHtml(f.name)}">${icon}<span>${_escHtml(name)}</span></div>`;
  }).join('');

  results.querySelectorAll('.qs-item').forEach(item => {
    item.addEventListener('click', () => {
      const fname = item.dataset.file;
      const displayName = fname.replace('.md','').replace('.canvas','');
      openFileInEditor(displayName);
      closeQuickSwitcher();
    });
  });
}

// ── Command Palette ───────────────────────────────────────
function openCommandPalette() {
  $('command-palette-modal').classList.remove('hidden');
  const input = $('cp-input');
  input.value = '';
  renderCommandResults('');
  setTimeout(() => input.focus(), 50);
}

function closeCommandPalette() {
  $('command-palette-modal').classList.add('hidden');
}

function renderCommandResults(query) {
  const results = $('cp-results');
  const filtered = query
    ? COMMANDS.filter(c => c.label.toLowerCase().includes(query.toLowerCase()))
    : COMMANDS;

  if (!filtered.length) {
    results.innerHTML = `<div class="cp-item" style="color:var(--text-muted)">No matching commands</div>`;
    return;
  }

  results.innerHTML = filtered.map((c, i) => {
    const unimpl = !c.id;
    // Trailing annotation: live chord from the registry for implemented commands
    // (falls back to the static `shortcut` hint only for commands the registry
    // doesn't track at all), "not available" badge for unimplemented. The
    // registry is the single source of truth for display for any command it
    // knows about — falling back to the static hint for a registry-known
    // command with no live chords would show a shortcut that no longer works
    // for a command the user explicitly unbound.
    const isRegistryCommand = c.id && Object.prototype.hasOwnProperty.call(DEFAULT_HOTKEYS, c.id);
    const liveChords = c.id && state.hotkeys && state.hotkeys[c.id];
    const shortcut = liveChords && liveChords.length
      ? _escHtml(liveChords.map(chordToDisplay).join(' / ')) // chord text isn't trusted
      : isRegistryCommand ? '' : c.shortcut;
    const trailing = shortcut
      ? `<span class="cp-item-shortcut">${shortcut}</span>`
      : unimpl
        ? `<span class="cp-item-badge">not available</span>`
        : '';
    return `
    <div class="cp-item${i === 0 && !unimpl ? ' selected' : ''}${unimpl ? ' cp-item-unimplemented' : ''}" data-cmd-id="${c.id || ''}" data-cmd-label="${c.label}">
      <svg viewBox="0 0 24 24" width="14" height="14"><polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/></svg>
      <span>${c.label}</span>
      ${trailing}
    </div>`;
  }).join('');

  results.querySelectorAll('.cp-item').forEach(item => {
    item.addEventListener('click', () => {
      const cmdId = item.dataset.cmdId;
      if (!cmdId) {
        // Unimplemented: the palette already labels these — do nothing on click.
        return;
      }
      closeCommandPalette();
      handleAction(cmdId, null);
    });
  });
}

// ── New Note Modal ────────────────────────────────────────
function openNewNoteModal() {
  $('new-note-modal').classList.remove('hidden');
  const input = $('new-note-input');
  input.value = '';
  setTimeout(() => input.focus(), 50);
}

function closeNewNoteModal() {
  $('new-note-modal').classList.add('hidden');
}

function confirmNewNote() {
  const input = $('new-note-input');
  let name = input.value.trim();
  if (!name) return;
  if (!name.endsWith('.md')) name += '.md';
  VAULT.push({ type: 'file', name, depth: 0 });
  renderFileTree();
  closeNewNoteModal();
  openFileInEditor(name.replace('.md',''));
  showToast(`Created: ${name}`);
}

// ── Toast ─────────────────────────────────────────────────
let toastTimer = null;
function showToast(msg) {
  const toast = $('toast');
  toast.textContent = msg;
  toast.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => toast.classList.remove('show'), 2500);
}

// ── Context menu ──────────────────────────────────────────
function showContextMenu(x, y, items) {
  const menu = $('context-menu');
  menu.innerHTML = '';

  items.forEach(item => {
    if (!item) {
      const sep = document.createElement('div');
      sep.className = 'context-menu-separator';
      menu.appendChild(sep);
    } else {
      const el = document.createElement('div');
      el.className = 'context-menu-item' + (item.danger ? ' danger' : '');
      el.innerHTML = `<span>${item.label}</span>${item.shortcut ? `<span class="context-menu-shortcut">${item.shortcut}</span>` : ''}`;
      el.addEventListener('click', () => { item.action?.(); hideContextMenu(); });
      menu.appendChild(el);
    }
  });

  menu.classList.remove('hidden');
  const rect = menu.getBoundingClientRect();
  const vw = window.innerWidth, vh = window.innerHeight;
  menu.style.left = Math.min(x, vw - rect.width - 8) + 'px';
  menu.style.top  = Math.min(y, vh - rect.height - 8) + 'px';
}

function hideContextMenu() {
  $('context-menu').classList.add('hidden');
}

// ── Error dialog (EH-0012) ────────────────────────────────
// Show a small blocking error dialog with a single OK button.
// Used for errors that a transient toast would not make obvious
// (NoVault, OutsideVault, InvalidPath).
function showErrorDialog(msg) {
  const el = $('error-dialog-message');
  if (el) el.textContent = msg;
  $('error-dialog')?.classList.remove('hidden');
}

function closeErrorDialog() {
  $('error-dialog')?.classList.add('hidden');
}

// ── Confirm-delete dialog (EH-0012) ──────────────────────
// Returns a Promise<boolean>: true if the user confirmed, false if cancelled.
// The `name` param is the vault-relative path shown in the prompt.
// Dialog element must exist in HTML (#confirm-delete-dialog).
let _confirmDeleteResolve = null;

function showConfirmDeleteDialog(name) {
  const label = $('confirm-delete-name');
  if (label) label.textContent = name;
  $('confirm-delete-dialog')?.classList.remove('hidden');
  return new Promise(resolve => {
    _confirmDeleteResolve = resolve;
  });
}

function _resolveConfirmDelete(confirmed) {
  $('confirm-delete-dialog')?.classList.add('hidden');
  if (_confirmDeleteResolve) {
    _confirmDeleteResolve(confirmed);
    _confirmDeleteResolve = null;
  }
}

// Called by the "Delete" button in the confirm-delete dialog.
function confirmDeleteAccept() {
  _resolveConfirmDelete(true);
}

// Called by the "Cancel" button in the confirm-delete dialog.
function confirmDeleteCancel() {
  _resolveConfirmDelete(false);
}

// ── Tooltip ───────────────────────────────────────────────
function setupTooltips() {
  const tip = $('tooltip');
  let timer;

  document.addEventListener('mouseover', e => {
    const el = e.target.closest('[title]');
    if (!el) return;
    const title = el.getAttribute('title');
    if (!title) return;

    timer = setTimeout(() => {
      tip.textContent = title;
      tip.classList.remove('hidden');
      const r = el.getBoundingClientRect();
      tip.style.left = r.left + r.width / 2 - tip.offsetWidth / 2 + 'px';
      tip.style.top  = r.bottom + 6 + 'px';
    }, 600);
  });

  document.addEventListener('mouseout', () => {
    clearTimeout(timer);
    tip.classList.add('hidden');
  });
}
