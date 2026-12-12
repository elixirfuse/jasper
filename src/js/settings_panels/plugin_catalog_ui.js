/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/plugin_catalog_ui.js
   Community plugins: Browse the Obsidian registry and Check for updates.
   All network access is in Rust (plugin_catalog.rs, GitHub hosts only).
   Install/update always asks first; a fresh install is then trusted and
   enabled exactly like Install from folder, and an update re-pins the
   SHA-256 of the new main.js only for a plugin that was already enabled.
   ═══════════════════════════════════════════════════════ */

'use strict';

const CATALOG_MAX_RESULTS = 50;
let _catalogEntries = null;
// Refreshed on every panel init so handlers bound once see current state.
let _catalogInstalledIds = new Set();

function _catalogMatches(entries, query, limit) {
  const q = (query || '').trim().toLowerCase();
  const hits = !q ? entries : entries.filter(e =>
    e.name.toLowerCase().includes(q) || e.id.toLowerCase().includes(q)
    || (e.author || '').toLowerCase().includes(q) || (e.description || '').toLowerCase().includes(q));
  return hits.slice(0, limit);
}

function _renderCatalogResults(installedIds) {
  const list = $('community-catalog-results');
  const status = $('community-catalog-status');
  if (!list || !_catalogEntries) return;
  const query = ($('community-catalog-search') || {}).value || '';
  const shown = _catalogMatches(_catalogEntries, query, CATALOG_MAX_RESULTS);
  if (status) {
    status.textContent = I18n.t('settings.community_plugins.catalog_count',
      { shown: shown.length, total: _catalogEntries.length });
  }
  list.innerHTML = shown.map(e => {
    const installed = installedIds.has(e.id);
    const author = e.author ? ' · ' + I18n.t('settings.community_plugins.by_author', { author: _escapeHtml(e.author) }) : '';
    return `
      <div class="settings-item settings-item--top">
        <div class="settings-item-info">
          <div class="settings-item-label">${_escapeHtml(e.name)}</div>
          <div class="settings-item-desc">${_escapeHtml(e.repo)}${author}</div>
          <div class="settings-item-desc">${_escapeHtml(e.description || '')}</div>
        </div>
        <div class="settings-item-control">
          <button class="settings-btn${installed ? '' : ' primary'} catalog-install-btn" data-id="${_escapeHtml(e.id)}" ${installed ? 'disabled' : ''}>${
            _escapeHtml(I18n.t(installed ? 'settings.community_plugins.catalog_installed' : 'settings.community_plugins.catalog_install_btn'))}</button>
        </div>
      </div>`;
  }).join('');
}

// Second confirm when the Rust scan found Node/Electron requires or the
// manifest is desktop-only. A heuristic: true when clean or accepted.
async function _confirmCatalogCompat(manifest, entry) {
  const c = manifest && manifest.compat;
  if (!c || (!c.desktop_only && !(c.unsupported_modules || []).length)) return true;
  const parts = [];
  if (c.desktop_only) parts.push(I18n.t('settings.community_plugins.compat_desktop_only'));
  if ((c.unsupported_modules || []).length) {
    parts.push(I18n.t('settings.community_plugins.compat_modules', { modules: c.unsupported_modules.join(', ') }));
  }
  return await window.confirm(I18n.t('settings.community_plugins.compat_warning',
    { name: manifest.name || entry.name, details: parts.join('; ') }));
}

// Install or update `entry` ({id, name, author, repo}). `update` carries
// {current, latest} for the confirm text. Returns true on success.
async function _installFromCatalog(entry, update) {
  const msg = update
    ? I18n.t('settings.community_plugins.update_confirm', { name: entry.name, current: update.current, latest: update.latest })
    : I18n.t('settings.community_plugins.catalog_install_confirm', { name: entry.name, author: entry.author || '?', repo: entry.repo });
  if (!(await window.confirm(msg))) return false;
  try {
    // Fields of the installed manifest plus `compat` (plugin_catalog.rs).
    const manifest = await api.pluginCatalogInstall(entry.id, entry.repo);
    const vaultId = state.activeVaultId;
    const wasEnabled = _communityEnabledSet.has(manifest.id);
    // Files are on disk but nothing has run yet: trust is what lets main.js
    // execute, so the compatibility warning has to come before it.
    if (!(await _confirmCatalogCompat(manifest, entry))) {
      // A declined fresh install is removed. A declined update keeps the new
      // files untrusted, so the plugin stays off until re-enabled.
      if (!update) await api.uninstallPlugin(manifest.id);
      showToast(I18n.t('settings.community_plugins.compat_declined', { name: manifest.name || entry.name }));
      return Boolean(update);
    }
    if (vaultId && (!update || wasEnabled)) {
      // Same consent gate as Install from folder: trust (pins the reviewed
      // main.js hash) before the id is persisted as enabled.
      await api.trustPlugin(vaultId, manifest.id, manifest.main_hash);
      if (!wasEnabled) {
        _communityEnabledSet.add(manifest.id);
        await api.setCommunityPlugins(Array.from(_communityEnabledSet));
      }
    }
    if (typeof _shutdownPlugins === 'function') await _shutdownPlugins();
    if (typeof _bootPlugins === 'function') await _bootPlugins(state.settings?.vault_path || '');
    showToast(update
      ? I18n.t('settings.community_plugins.updated_toast', { name: entry.name, version: manifest.version || update.latest })
      : I18n.t('settings.community_plugins.installed_toast', { name: manifest.name || entry.name }));
    return true;
  } catch (err) {
    showToast(I18n.t('settings.community_plugins.install_failed', { message: err.message || err.code }));
    return false;
  }
}

// Wire Browse + Check for updates. Called from _initCommunityPluginsPanel
// with the installed ids so already-installed plugins show as such.
function _initPluginCatalogUi(installedIds) {
  _catalogInstalledIds = installedIds;
  const browseBtn = $('community-browse-btn');
  const box = $('community-catalog');
  const search = $('community-catalog-search');
  const results = $('community-catalog-results');
  if (browseBtn && !browseBtn.dataset.bound) {
    browseBtn.dataset.bound = '1';
    browseBtn.addEventListener('click', async () => {
      box.hidden = false;
      search.focus();
      if (_catalogEntries) { _renderCatalogResults(_catalogInstalledIds); return; }
      $('community-catalog-status').textContent = I18n.t('settings.community_plugins.catalog_loading');
      try {
        _catalogEntries = await api.pluginCatalogList();
        _renderCatalogResults(_catalogInstalledIds);
      } catch (err) {
        $('community-catalog-status').textContent =
          I18n.t('settings.community_plugins.catalog_error', { message: err.message || err.code });
      }
    });
    search.addEventListener('input', () => _renderCatalogResults(_catalogInstalledIds));
    results.addEventListener('click', async (e) => {
      const btn = e.target.closest('.catalog-install-btn');
      if (!btn || btn.disabled) return;
      const entry = (_catalogEntries || []).find(x => x.id === btn.getAttribute('data-id'));
      if (!entry) return;
      btn.disabled = true;
      if (await _installFromCatalog(entry, null)) {
        _catalogInstalledIds.add(entry.id);
        await _initCommunityPluginsPanel();
      } else {
        btn.disabled = false;
      }
    });
  }

  const updatesBtn = $('community-updates-btn');
  const updatesBox = $('community-updates');
  if (updatesBtn && !updatesBtn.dataset.bound) {
    updatesBtn.dataset.bound = '1';
    updatesBtn.addEventListener('click', async () => {
      updatesBox.textContent = I18n.t('settings.community_plugins.updates_checking');
      let updates;
      // Obsidian's kill-lists; a failure here must not hide available updates.
      // Promise.resolve().then so a synchronous throw is caught too.
      const flaggedP = Promise.resolve().then(() => api.pluginCatalogFlagged()).catch(err => {
        console.warn('[plugins] deprecation/removed lists unavailable:', err);
        return [];
      });
      try {
        updates = await api.pluginCatalogCheckUpdates();
      } catch (err) {
        updatesBox.textContent = I18n.t('settings.community_plugins.catalog_error', { message: err.message || err.code });
        return;
      }
      const flagged = await flaggedP;
      const flaggedHtml = flagged.map(f => `
        <div class="settings-item catalog-flagged">
          <div class="settings-item-info">
            ${f.deprecated ? `<div class="settings-item-desc">${_escapeHtml(I18n.t('settings.community_plugins.flagged_deprecated', { name: f.name, version: f.version }))}</div>` : ''}
            ${f.removed_reason != null ? `<div class="settings-item-desc">${_escapeHtml(I18n.t('settings.community_plugins.flagged_removed', { name: f.name, reason: f.removed_reason || '?' }))}</div>` : ''}
          </div>
        </div>`).join('');
      if (!updates.length) {
        updatesBox.innerHTML = flaggedHtml;
        updatesBox.insertAdjacentText('beforeend', I18n.t('settings.community_plugins.updates_none'));
        return;
      }
      updatesBox.innerHTML = flaggedHtml + updates.map((u, i) => `
        <div class="settings-item">
          <div class="settings-item-info">
            <div class="settings-item-label">${_escapeHtml(u.name)}</div>
            <div class="settings-item-desc">${_escapeHtml(u.current)} → ${_escapeHtml(u.latest)}</div>
          </div>
          <div class="settings-item-control">
            <button class="settings-btn primary catalog-update-btn" data-index="${i}">${
              _escapeHtml(I18n.t('settings.community_plugins.update_btn', { version: u.latest }))}</button>
          </div>
        </div>`).join('');
      updatesBox.querySelectorAll('.catalog-update-btn').forEach(btn => {
        btn.addEventListener('click', async () => {
          const u = updates[Number(btn.getAttribute('data-index'))];
          btn.disabled = true;
          const ok = await _installFromCatalog({ id: u.id, name: u.name, repo: u.repo }, u);
          if (ok) btn.closest('.settings-item').remove();
          else btn.disabled = false;
        });
      });
    });
  }
}
