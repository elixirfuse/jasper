/* ═══════════════════════════════════════════════════════
   JASPER UI — modals.js
   Quick switcher, command palette, new note dialog, toast,
   context menu, tooltips, and general dialogs.
   ═══════════════════════════════════════════════════════ */

'use strict';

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
    return `<div class="qs-item${i === 0 ? ' selected' : ''}" data-file="${_escapeHtml(f.name)}" data-path="${_escapeHtml(f.rel_path || '')}">${icon}<span>${_escapeHtml(name)}</span></div>`;
  }).join('');

  results.querySelectorAll('.qs-item').forEach(item => {
    item.addEventListener('click', () => {
      const fname = item.dataset.file;
      const displayName = fname.replace('.md','').replace('.canvas','');
      // Pass rel_path so the tab is vault-backed (loads content, saves edits);
      // without it openFileInEditor creates a pathless shell.
      openFileInEditor(displayName, item.dataset.path || undefined);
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
      ? _escapeHtml(liveChords.map(chordToDisplay).join(' / ')) // chord text isn't trusted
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

async function confirmNewNote() {
  const input = $('new-note-input');
  let name = input.value.trim();
  if (!name) return;
  if (!name.endsWith('.md')) name += '.md';
  closeNewNoteModal();
  await createAndOpenNote(name, name.replace('.md',''));
}

// Create a root-level file on disk (via the backend) then open it by its real
// rel_path. Shared by the new-note dialog, daily-note, and canvas actions so a
// tab has a valid backing path from the start, ensuring files survive the next tree refresh.
// `content` seeds a new file; an existing file is opened as-is.
async function createAndOpenNote(name, displayName, content = '') {
  const rel = name; // root-level: rel_path == name
  try {
    const node = await api.createNote(rel, content);
    VAULT.push({ type: 'file', name, depth: 0, rel_path: node.rel_path });
    renderFileTree();
    openFileInEditor(displayName, node.rel_path);
    showToast(`Created: ${name}`);
  } catch (e) {
    if (e && e.code === 'AlreadyExists') {
      openFileInEditor(displayName, rel); // already on disk — just open it
    } else {
      showToast(`Create failed: ${e && (e.message || e.code) || e}`);
    }
  }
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

  const msgEl = document.querySelector('#confirm-delete-dialog .confirm-dialog-message');
  const subEl = document.querySelector('#confirm-delete-dialog .confirm-dialog-sub');
  
  if (msgEl) {
    msgEl.innerHTML = I18n.t('dialog.confirm_delete', { name: `<strong id="confirm-delete-name">${_escapeHtml(name)}</strong>` });
  }
  if (subEl) {
    const mode = (state.vaultConfig && state.vaultConfig.delete_mode) || 'trash';
    if (mode === 'permanent') {
      subEl.setAttribute('data-i18n-text', 'dialog.confirm_delete_sub_permanent');
      subEl.textContent = I18n.t('dialog.confirm_delete_sub_permanent');
    } else {
      subEl.setAttribute('data-i18n-text', 'dialog.confirm_delete_sub_trash');
      subEl.textContent = I18n.t('dialog.confirm_delete_sub_trash');
    }
  }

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
