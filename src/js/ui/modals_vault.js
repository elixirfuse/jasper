/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_vault.js
   Obsidian-style vault switcher and manager.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Vault manager ─────────────────────────────────────────
// Obsidian-style vault switcher: list registered vaults, open/switch, create a
// new vault, open a folder as a vault, or remove one from the list.
// Opened non-dismissable when no vault is loaded (nothing to fall back to),
// dismissable from the bottom-left vault-name switcher.
let _vaultManagerDismissable = true;
const _vaultPathById = new Map();

function openVaultManager(opts) {
  opts = opts || {};
  _vaultManagerDismissable = opts.dismissable !== false;
  const closeBtn = $('vault-manager-close');
  if (closeBtn) closeBtn.style.display = _vaultManagerDismissable ? '' : 'none';
  $('vault-manager-bypass')?.classList.toggle('hidden', _vaultManagerDismissable);
  // Import writes into the open vault, so it needs one.
  const importBtn = $('vault-import-btn');
  if (importBtn) {
    const noVault = !(typeof state !== 'undefined' && state.vaultOpen);
    importBtn.disabled = noVault;
    // A disabled button with no reason reads as broken: say what unlocks it.
    importBtn.title = noVault ? I18n.t('import.no_vault') : '';
  }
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
  _vaultPathById.clear();
  vaults.forEach(v => { if (v && v.id) _vaultPathById.set(v.id, v.path || ''); });

  if (!vaults.length) {
    list.innerHTML = `<div class="vault-empty" data-i18n-text="vault.none">No vaults yet. Create one or open a folder.</div>`;
    translateDOMTree(list);
    return;
  }

  // _escapeHtml (file_tree.js) escapes quotes too — vault paths are untrusted
  // (a synced folder path can carry attacker-chosen segments).
  list.innerHTML = vaults.map(v => {
    const name = _vaultDisplayName(v.path);
    const badge = (v.open ? ` <span class="vault-open-badge" data-i18n-text="vault.open_badge">open</span>` : '') +
      (v.temporary ? ` <span class="vault-open-badge" data-i18n-text="vault.temporary_badge">temporary</span>` : '');
    return `<div class="vault-row" data-id="${_escapeHtml(v.id)}">
        <div class="vault-row-main" data-role="open">
          <span class="vault-row-name">${_escapeHtml(name)}${badge}</span>
          <span class="vault-row-path">${_escapeHtml(v.path)}</span>
        </div>
        <button class="vault-row-remove" data-role="remove" title="Remove from list" aria-label="Remove from list" data-i18n-title="vault.remove" data-i18n-aria-label="vault.remove">×</button>
      </div>`;
  }).join('');
  translateDOMTree(list);

  list.querySelectorAll('.vault-row').forEach(row => {
    const id = row.dataset.id;
    const main = row.querySelector('[data-role="open"]');
    // One vault per window (Obsidian's model): a plain click opens the vault
    // in its own window when this window already shows a vault (or focuses
    // the window that has it); Cmd/Ctrl-click replaces this window's vault
    // (vault.open_here_hint). With no vault here, a click opens it here.
    if (main) {
      main.title = I18n.t('vault.open_here_hint');
      main.addEventListener('click', e => _vaultManagerOpen(id, { replace: !!(e.metaKey || e.ctrlKey) }));
    }
    const rm = row.querySelector('[data-role="remove"]');
    if (rm) rm.addEventListener('click', e => { e.stopPropagation(); _vaultManagerRemove(id); });
  });
}

// opts.replace (Cmd/Ctrl-click) forces "open in this window".
async function _vaultManagerOpen(id, opts) {
  const replace = !!(opts && opts.replace);
  const st = typeof state !== 'undefined' ? state : {};
  const here = replace || !st.vaultOpen || st.activeVaultId === id ||
    typeof api.openVaultWindow !== 'function';
  try {
    if (!here) {
      await api.openVaultWindow(id);
      closeVaultManager(true);
      return;
    }
    // Flush + unload the outgoing vault BEFORE the backend switches roots.
    if (!(await _prepareVaultSwitch())) return;
    const nodes = await api.openVault(id);
    await _applyOpenedVault(nodes, { id, path: _vaultPathById.get(id) || '' });
    closeVaultManager(true);
  } catch (err) {
    await _abortVaultSwitch();
    // The backend focused the window that already has this vault open.
    if (err && err.code === 'AlreadyExists') {
      showToast(I18n.t('vault.open_elsewhere'));
      closeVaultManager(true);
      return;
    }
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
  _clearVaultCreateConflict();
  const nameEl = $('vault-create-name');
  const parentEl = $('vault-create-parent');
  if (nameEl) {
    nameEl.value = '';
    if (!nameEl._conflictBound) {
      nameEl._conflictBound = true;
      nameEl.addEventListener('input', _clearVaultCreateConflict);
    }
  }
  if (parentEl) parentEl.value = '';
  _populateVaultCopyFrom();
  setTimeout(() => nameEl && nameEl.focus(), 50);
}

// "Copy settings from": list registered (non-temporary) vaults by id. The
// backend resolves the id against the registry, never a frontend path.
async function _populateVaultCopyFrom() {
  const sel = $('vault-create-copy-from');
  if (!sel) return;
  let vaults = [];
  try { vaults = (await api.listVaults()) || []; } catch (_) { vaults = []; }
  sel.innerHTML = `<option value="" data-i18n-text="vault.copy_from_none">None</option>` +
    vaults.filter(v => !v.temporary).map(v =>
      `<option value="${_escapeHtml(v.id)}">${_escapeHtml(_vaultDisplayName(v.path))}</option>`
    ).join('');
  translateDOMTree(sel);
  sel.value = '';
  if (!sel._copyBound) {
    sel._copyBound = true;
    sel.addEventListener('change', _syncVaultCopyOptions);
  }
  _syncVaultCopyOptions();
}

function _syncVaultCopyOptions() {
  const sel = $('vault-create-copy-from');
  $('vault-copy-options')?.classList.toggle('hidden', !(sel && sel.value));
}

// { copyFrom, copy } for create_vault, or nulls when no source is chosen.
function _vaultCopySelection() {
  const id = $('vault-create-copy-from')?.value || '';
  if (!id) return { copyFrom: null, copy: null };
  const copy = {};
  document.querySelectorAll('#vault-copy-options input[data-copy]').forEach(cb => {
    copy[cb.dataset.copy] = cb.checked;
  });
  return { copyFrom: id, copy };
}

function _hideVaultCreateForm() {
  $('vault-create-form')?.classList.add('hidden');
  $('vault-manager-actions')?.classList.remove('hidden');
  _clearVaultCreateConflict();
}

function _clearVaultCreateConflict() {
  $('vault-create-conflict')?.classList.add('hidden');
  $('vault-conflict-overwrite')?.classList.add('hidden');
  $('vault-conflict-note')?.classList.add('hidden');
}

function _showVaultCreateConflict(info) {
  const box = $('vault-create-conflict');
  if (!box) return;
  let msgKey = 'vault.exists_folder';
  if (info.has_jasper) msgKey = 'vault.exists_jasper';
  else if (info.has_obsidian) msgKey = 'vault.exists_obsidian';
  else if (info.is_empty) msgKey = 'vault.exists_empty';

  const msgEl = $('vault-conflict-msg');
  if (msgEl) msgEl.textContent = I18n.t(msgKey, { count: info.entry_count });
  const pathEl = $('vault-conflict-path');
  if (pathEl) pathEl.textContent = info.target_path || '';

  const openBtn = $('vault-conflict-open');
  if (openBtn) {
    const openKey = info.is_empty ? 'vault.use_empty_folder' : 'vault.open_existing';
    openBtn.setAttribute('data-i18n-text', openKey);
    openBtn.textContent = I18n.t(openKey);
  }
  $('vault-conflict-overwrite')?.classList.toggle('hidden', !!info.is_empty);
  $('vault-conflict-note')?.classList.toggle('hidden', !!info.is_empty);
  box.classList.remove('hidden');
}

async function _vaultManagerBrowse() {
  try {
    const folder = await api.pickFolder();
    if (folder) {
      $('vault-create-parent').value = folder;
      _clearVaultCreateConflict();
    }
  } catch (e) { console.error('pickFolder failed:', e); }
}

async function _vaultManagerCreateConfirm(mode) {
  const name = ($('vault-create-name')?.value || '').trim();
  const parent = ($('vault-create-parent')?.value || '').trim();
  if (!name) { showToast(I18n.t('vault.need_name')); return; }
  if (!parent) { showToast(I18n.t('vault.need_location')); return; }
  try {
    const { copyFrom, copy } = _vaultCopySelection();
    if (!(await _prepareVaultSwitch())) return; // before the backend opens the new vault
    const nodes = mode
      ? await api.createVault(parent, name, copyFrom, copy, mode)
      : await api.createVault(parent, name, copyFrom, copy);
    _clearVaultCreateConflict();
    await _applyOpenedVault(nodes);
    closeVaultManager(true);
  } catch (err) {
    await _abortVaultSwitch();
    if (!mode && err && err.code === 'AlreadyExists' && typeof api.inspectVaultTarget === 'function') {
      let info = null;
      try { info = await api.inspectVaultTarget(parent, name); } catch (_) { info = null; }
      if (info && info.exists) {
        if (info.nested_conflict) { showToast(I18n.t('vault.exists_nested')); return; }
        if (!info.is_dir || info.is_symlink) { showToast(I18n.t('vault.exists_not_dir')); return; }
        _showVaultCreateConflict(info);
        return;
      }
    }
    showToast(`${I18n.t('vault.create_failed')}: ${err.message || err.code}`);
  }
}

function _vaultManagerBrowseWithout() {
  closeVaultManager(true);
  if (typeof api.promoteStarterWindow === 'function') {
    api.promoteStarterWindow().catch(() => {});
  }
  if (typeof updateVaultNameLabel === 'function') updateVaultNameLabel(null);
}

async function _vaultManagerOpenFolder() {
  try {
    // beforeOpen runs after the picker, so cancelling it unloads nothing.
    const nodes = await api.selectVault({ beforeOpen: _prepareVaultSwitch });
    if (!nodes) return; // cancelled
    await _applyOpenedVault(nodes);
    closeVaultManager(true);
  } catch (err) {
    await _abortVaultSwitch();
    showToast(`${I18n.t('vault.open_failed')}: ${err.message || err.code}`);
  }
}
