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

// First free root-level "Untitled.md", "Untitled 1.md", … (case-insensitive,
// matching the backend's containment checks). Bounded loop with a timestamp
// fallback so it can never spin forever.
function _uniqueUntitledName() {
  const taken = new Set(VAULT.filter(n => n.type === 'file').map(n => n.name.toLowerCase()));
  if (!taken.has('untitled.md')) return 'Untitled.md';
  for (let i = 1; i < 1000; i++) {
    const n = `Untitled ${i}.md`;
    if (!taken.has(n.toLowerCase())) return n;
  }
  return `Untitled ${Date.now()}.md`;
}

// Obsidian-style new note: create an Untitled file, open it, then focus its
// inline title so typing a name renames the file (see _commitInlineTitleRename).
async function createUntitledNote() {
  const name = _uniqueUntitledName();
  await createAndOpenNote(name, name.replace(/\.md$/, ''));
  const leafId = _activeLeaf().id;
  const el = _leafEl(leafId, 'inline-title');
  if (!el) return;
  // Defer: openFileInEditor -> renderEditorForActiveTab just wrote the title.
  setTimeout(() => {
    el.focus();
    const range = document.createRange();
    range.selectNodeContents(el);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(range);
  }, 60);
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
// Custom tooltip that replaces native browser tooltips. The browser shows its
// own native tooltip for any element with a `title` attribute, which clashes
// with our custom one (double tooltip) and can clip off-screen near the left
// edge. We temporarily strip `title` on hover so only our custom tooltip
// appears, and restore it on mouseout so screen readers / aria still see it.
function setupTooltips() {
  const tip = $('tooltip');
  let timer;
  let _activeEl = null;

  function _restoreTitle() {
    if (!_activeEl) return;
    const saved = _activeEl.getAttribute('data-tooltip-title');
    if (saved) {
      _activeEl.setAttribute('title', saved);
      _activeEl.removeAttribute('data-tooltip-title');
    }
    _activeEl = null;
  }

  document.addEventListener('mouseover', e => {
    const el = e.target.closest('[title]');
    // If the cursor moved directly from one [title] element to another
    // (no mouseout in between), restore the old element's title first.
    if (!el || el !== _activeEl) _restoreTitle();
    if (!el) return;
    const title = el.getAttribute('title');
    if (!title) return;

    // Suppress the native browser tooltip by removing the title attribute
    // while our custom tooltip is showing.
    el.setAttribute('data-tooltip-title', title);
    el.removeAttribute('title');
    _activeEl = el;

    timer = setTimeout(() => {
      tip.textContent = title;
      tip.classList.remove('hidden');
      const r = el.getBoundingClientRect();
      tip.style.left = r.left + r.width / 2 - tip.offsetWidth / 2 + 'px';
      tip.style.top  = r.bottom + 6 + 'px';
    }, 600);
  });

  document.addEventListener('mouseout', e => {
    clearTimeout(timer);
    tip.classList.add('hidden');
    _restoreTitle();
  });
}

// ── Vault manager ─────────────────────────────────────────
// Obsidian-style vault switcher: list registered vaults, open/switch, create a
// new vault, open a folder as a vault, or remove one from the list.
// Opened non-dismissable when no vault is loaded (nothing to fall back to),
// dismissable from the bottom-left vault-name switcher.
let _vaultManagerDismissable = true;

function openVaultManager(opts) {
  opts = opts || {};
  _vaultManagerDismissable = opts.dismissable !== false;
  const closeBtn = $('vault-manager-close');
  if (closeBtn) closeBtn.style.display = _vaultManagerDismissable ? '' : 'none';
  _hideVaultCreateForm();
  $('vault-manager-modal').classList.remove('hidden');
  renderVaultManagerList();
}

// force=true bypasses the non-dismissable guard — used after a vault is
// successfully opened/created, when there IS now a vault to fall back to.
function closeVaultManager(force) {
  if (!force && !_vaultManagerDismissable) return;
  $('vault-manager-modal').classList.add('hidden');
  _hideVaultCreateForm();
}

// Derive a display name from a vault path (its final path segment).
function _vaultDisplayName(path) {
  const parts = String(path || '').split(/[\\/]/).filter(Boolean);
  return parts.length ? parts[parts.length - 1] : String(path || '');
}

async function renderVaultManagerList() {
  const list = $('vault-list');
  if (!list) return;
  let vaults = [];
  try { vaults = await api.listVaults(); } catch (e) { console.error('listVaults failed:', e); }
  vaults = (vaults || []).slice().sort((a, b) => (b.ts || 0) - (a.ts || 0));

  if (!vaults.length) {
    list.innerHTML = `<div class="vault-empty" data-i18n-text="vault.none">No vaults yet. Create one or open a folder.</div>`;
    translateDOMTree(list);
    return;
  }

  // _escapeHtml (file_tree.js) escapes quotes too — vault paths are untrusted
  // (a synced folder path can carry attacker-chosen segments).
  list.innerHTML = vaults.map(v => {
    const name = _vaultDisplayName(v.path);
    const badge = v.open ? ` <span class="vault-open-badge" data-i18n-text="vault.open_badge">open</span>` : '';
    return `<div class="vault-row" data-id="${_escapeHtml(v.id)}">
        <div class="vault-row-main" data-role="open">
          <span class="vault-row-name">${_escapeHtml(name)}${badge}</span>
          <span class="vault-row-path">${_escapeHtml(v.path)}</span>
        </div>
        <button class="vault-row-remove" data-role="remove" title="Remove from list" data-i18n-title="vault.remove">×</button>
      </div>`;
  }).join('');
  translateDOMTree(list);

  list.querySelectorAll('.vault-row').forEach(row => {
    const id = row.dataset.id;
    const main = row.querySelector('[data-role="open"]');
    if (main) main.addEventListener('click', () => _vaultManagerOpen(id));
    const rm = row.querySelector('[data-role="remove"]');
    if (rm) rm.addEventListener('click', e => { e.stopPropagation(); _vaultManagerRemove(id); });
  });
}

async function _vaultManagerOpen(id) {
  try {
    const nodes = await api.openVault(id);
    await _applyOpenedVault(nodes);
    closeVaultManager(true);
  } catch (err) {
    showToast(`${I18n.t('vault.open_failed')}: ${err.message || err.code}`);
  }
}

async function _vaultManagerRemove(id) {
  try {
    const ok = await api.removeVault(id);
    if (!ok) { showToast(I18n.t('vault.remove_failed')); return; }
    renderVaultManagerList();
  } catch (err) {
    showToast(`${I18n.t('vault.remove_failed')}: ${err.message || err.code}`);
  }
}

function _showVaultCreateForm() {
  $('vault-create-form')?.classList.remove('hidden');
  $('vault-manager-actions')?.classList.add('hidden');
  const nameEl = $('vault-create-name');
  const parentEl = $('vault-create-parent');
  if (nameEl) nameEl.value = '';
  if (parentEl) parentEl.value = '';
  setTimeout(() => nameEl && nameEl.focus(), 50);
}

function _hideVaultCreateForm() {
  $('vault-create-form')?.classList.add('hidden');
  $('vault-manager-actions')?.classList.remove('hidden');
}

async function _vaultManagerBrowse() {
  try {
    const folder = await api.pickFolder();
    if (folder) $('vault-create-parent').value = folder;
  } catch (e) { console.error('pickFolder failed:', e); }
}

async function _vaultManagerCreateConfirm() {
  const name = ($('vault-create-name')?.value || '').trim();
  const parent = ($('vault-create-parent')?.value || '').trim();
  if (!name) { showToast(I18n.t('vault.need_name')); return; }
  if (!parent) { showToast(I18n.t('vault.need_location')); return; }
  try {
    const nodes = await api.createVault(parent, name);
    await _applyOpenedVault(nodes);
    closeVaultManager(true);
  } catch (err) {
    showToast(`${I18n.t('vault.create_failed')}: ${err.message || err.code}`);
  }
}

async function _vaultManagerOpenFolder() {
  try {
    const nodes = await api.selectVault();
    if (!nodes) return; // cancelled
    await _applyOpenedVault(nodes);
    closeVaultManager(true);
  } catch (err) {
    showToast(`${I18n.t('vault.open_failed')}: ${err.message || err.code}`);
  }
}
