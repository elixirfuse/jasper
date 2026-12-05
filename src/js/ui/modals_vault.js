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
    const badge = (v.open ? ` <span class="vault-open-badge" data-i18n-text="vault.open_badge">open</span>` : '') +
      (v.temporary ? ` <span class="vault-open-badge" data-i18n-text="vault.temporary_badge">temporary</span>` : '');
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
    // Plain click and Cmd/Ctrl-click both REPLACE this window's vault: one
    // process-wide vault identity means a second full-vault window is not
    // supported (blocked on the per-window identity design). Cmd/Ctrl-click
    // is the documented explicit "open here" gesture (vault.open_here_hint).
    if (main) {
      main.title = I18n.t('vault.open_here_hint');
      main.addEventListener('click', e => _vaultManagerOpen(id, { replace: !!(e.metaKey || e.ctrlKey) }));
    }
    const rm = row.querySelector('[data-role="remove"]');
    if (rm) rm.addEventListener('click', e => { e.stopPropagation(); _vaultManagerRemove(id); });
  });
}

// opts.replace (Cmd/Ctrl-click) is accepted for clarity; plain click already
// replaces, so both go through the same single-window open path.
async function _vaultManagerOpen(id, opts) {
  void opts;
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
    const { copyFrom, copy } = _vaultCopySelection();
    const nodes = await api.createVault(parent, name, copyFrom, copy);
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
