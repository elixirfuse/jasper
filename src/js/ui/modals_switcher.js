/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_switcher.js
   Quick switcher and command palette.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Quick Switcher ────────────────────────────────────────
// Optional `pickMode` ({filter, onPick}) repurposes the switcher as a
// generic vault-file picker (used by canvas.js's canvas-add-from-note /
// canvas-add-media handlers) instead of its default "open in editor"
// behavior — additive, so the plain Ctrl+O flow (no argument) is unchanged.
let _qsPickMode = null;

function openQuickSwitcher(pickMode) {
  _qsPickMode = pickMode || null;
  $('quick-switcher-modal').classList.remove('hidden');
  const input = $('qs-input');
  input.value = '';
  renderQuickSwitcherResults('');
  setTimeout(() => input.focus(), 50);
}

function closeQuickSwitcher() {
  $('quick-switcher-modal').classList.add('hidden');
  _qsPickMode = null;
}

function renderQuickSwitcherResults(query) {
  const results = $('qs-results');
  const pickMode = _qsPickMode;
  const allFiles = VAULT.filter(f => f.type === 'file');
  const files = pickMode && typeof pickMode.filter === 'function'
    ? allFiles.filter(pickMode.filter)
    : allFiles;
  const filtered = query
    ? files.filter(f => f.name.toLowerCase().includes(query.toLowerCase()))
    : files;

  if (!filtered.length) {
    results.innerHTML = `<div class="qs-item" style="color:var(--text-muted)" data-i18n-text="generic.no_matching">${I18n.t("generic.no_matching")}</div>`;
    return;
  }

  results.innerHTML = filtered.map((f, i) => {
    const name = f.name.replace('.md','').replace('.canvas','');
    const icon = f.name.endsWith('.canvas')
      ? `<svg viewBox="0 0 24 24" width="14" height="14"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></svg>`
      : `<svg viewBox="0 0 24 24" width="14" height="14"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>`;
    return `<div class="qs-item${i === 0 ? ' selected' : ''}" data-file="${_escapeHtml(f.name)}" data-path="${_escapeHtml(f.rel_path || '')}">${icon}<span>${_escapeHtml(name)}</span></div>`;
  }).join('');

  results.querySelectorAll('.qs-item').forEach(item => {
    item.addEventListener('click', () => {
      const fname = item.dataset.file;
      const path = item.dataset.path || undefined;
      if (pickMode && typeof pickMode.onPick === 'function') {
        pickMode.onPick(filtered.find(f => f.name === fname && (f.rel_path || undefined) === path) || { name: fname, rel_path: path });
        closeQuickSwitcher();
        return;
      }
      const displayName = fname.replace('.md','').replace('.canvas','');
      // Pass rel_path so the tab is vault-backed (loads content, saves edits);
      // without it openFileInEditor creates a pathless shell.
      openFileInEditor(displayName, path);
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
  const commandsWithTranslatedLabels = COMMANDS.map(c => {
    const translatedLabel = c.id ? I18n.t("commands." + c.id) : c.label;
    const label = (translatedLabel && translatedLabel !== "commands." + c.id) ? translatedLabel : c.label;
    return { ...c, label };
  });

  const filtered = query
    ? commandsWithTranslatedLabels.filter(c => c.label.toLowerCase().includes(query.toLowerCase()))
    : commandsWithTranslatedLabels;

  if (!filtered.length) {
    results.innerHTML = `<div class="cp-item" style="color:var(--text-muted)" data-i18n-text="commands.no_matching">${I18n.t("commands.no_matching")}</div>`;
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
      ? _escapeHtml(liveChords.map(chordToDisplay).join(' / ')) // chord text isn't trusted
      : isRegistryCommand ? '' : c.shortcut;
    const trailing = shortcut
      ? `<span class="cp-item-shortcut">${shortcut}</span>`
      : unimpl
        ? `<span class="cp-item-badge">not available</span>`
        : '';
    return `
    <div class="cp-item${i === 0 && !unimpl ? ' selected' : ''}${unimpl ? ' cp-item-unimplemented' : ''}" data-cmd-id="${c.id || ''}" data-cmd-label="${_escapeHtml(c.label)}">
      <svg viewBox="0 0 24 24" width="14" height="14"><polyline points="4 17 10 11 4 5"/><line x1="12" y1="19" x2="20" y2="19"/></svg>
      <span>${_escapeHtml(c.label)}</span>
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
