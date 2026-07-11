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
