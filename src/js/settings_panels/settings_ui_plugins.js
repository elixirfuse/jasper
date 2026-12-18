/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui_plugins.js
   Core and community plugin settings panel initialization.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Plugin enable-state panel init (TODO.md §11) ───────────────────────────

function _bindCorePluginSearch() {
  const input = document.querySelector('#settings-content .settings-search-input');
  if (!input || input.dataset.bound) return;
  input.dataset.bound = '1';
  input.addEventListener('input', () => {
    const q = input.value.trim().toLowerCase();
    for (const row of document.querySelectorAll('#settings-content .settings-item')) {
      row.style.display = !q || row.textContent.toLowerCase().includes(q) ? '' : 'none';
    }
  });
}

function syncCorePluginUi() {
  if (typeof syncPublishPluginUi === 'function') syncPublishPluginUi();
  if (typeof syncSlashCommandsUi === 'function') syncSlashCommandsUi();
  const s = state.corePluginStates;
  const unBtn = $('ribbon-unique-note-btn');
  if (unBtn) unBtn.hidden = !(s && s['unique-note-creator']);
  const rnBtn = $('ribbon-random-note-btn');
  if (rnBtn) rnBtn.hidden = !(s && s['random-note']);
  const wvBtn = $('ribbon-web-viewer-btn');
  if (wvBtn) wvBtn.hidden = !(s && s['web-viewer']);
  if (s && !s['web-viewer'] && typeof disposeAllWebViewers === 'function') {
    disposeAllWebViewers();
  }
}

async function _initCorePluginsPanel() {
  _bindCorePluginSearch();
  document.querySelectorAll('#settings-content .core-plugin-options-btn[data-core-options-id]').forEach(btn => {
    const pid = btn.getAttribute('data-core-options-id');
    if (pid) {
      btn.setAttribute('aria-label', `${I18n.t('settings.core_plugins.plugin_name.' + pid)} — ${I18n.t('settings.community_plugins.opt_title')}`);
    }
    btn.addEventListener('click', () => {
      if (pid) renderSettingsPanel('core-plugin:' + pid);
    });
  });
  if (!window.__TAURI__) return;
  let states;
  try {
    states = await api.getCorePlugins();
  } catch (err) {
    console.warn('[settings] getCorePlugins failed, using shipped defaults', err);
    return;
  }
  const toggles = document.querySelectorAll('#settings-content input[data-plugin-id]');
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.checked = !!states[id];
    cb.addEventListener('change', () => {
      states[id] = cb.checked;
      state.corePluginStates = Object.assign({}, states);
      if (typeof mountSidebarViews === 'function') mountSidebarViews();
      syncCorePluginUi();
      api.setCorePlugins(states).catch(err => {
        console.error('[settings] setCorePlugins failed', err);
      });
    });
  }
}

function _pluginFundingUrl(p) {
  let raw = p && p.fundingUrl;
  if (raw && typeof raw === 'object') raw = Object.values(raw).find(v => typeof v === 'string');
  if (typeof raw !== 'string' || raw.length > 2048) return null;
  try {
    const u = new URL(raw);
    return u.protocol === 'https:' || u.protocol === 'http:' ? u.href : null;
  } catch (_) {
    return null;
  }
}

function _openPluginHotkeys(pluginId) {
  selectSettingsTab('hotkeys');
  const filter = $('hotkeys-filter');
  if (filter) filter.value = pluginId + ':';
  if (typeof renderHotkeysPanel === 'function') renderHotkeysPanel(pluginId + ':');
}

function _openPluginFunding(url) {
  const a = document.createElement('a');
  a.href = url;
  a.rel = 'noopener noreferrer';
  a.click();
}

function _renderCommunityPluginRow(p, enabled, statusInfo) {
  const id = p.id || '';
  const safeId = _escapeHtml(id);
  const safeName = _escapeHtml(p.name || id);
  const safeDesc = _escapeHtml(p.description || '');
  const author = (p.author && p.author.trim())
    ? p.author.trim()
    : I18n.t('settings.community_plugins.default_author');
  const authorText = ' · ' + I18n.t('settings.community_plugins.by_author', { author: _escapeHtml(author) });
  const verText = I18n.t('settings.community_plugins.version_label', { ver: _escapeHtml(p.version || '') });
  const funding = _pluginFundingUrl(p);
  const trustStatus = statusInfo?.trust_status || 'trusted';
  // Truthful toggle: a changed or untrusted plugin is NOT running even if
  // listed in community-plugins.json, so keep the switch unchecked.
  const effectivelyEnabled = enabled && trustStatus === 'trusted';
  let statusBadge = '';
  let retrustBtn = '';
  if (trustStatus === 'changed') {
    statusBadge = `<div class="settings-item-desc plugin-status-badge mod-warning">${_escapeHtml(I18n.t('settings.community_plugins.status_changed'))}</div>`;
    retrustBtn = `<button class="settings-btn community-retrust-btn" data-plugin-id="${safeId}">${_escapeHtml(I18n.t('settings.community_plugins.retrust_btn'))}</button>`;
  } else if (enabled && trustStatus === 'untrusted') {
    statusBadge = `<div class="settings-item-desc plugin-status-badge mod-warning">${_escapeHtml(I18n.t('settings.community_plugins.status_untrusted'))}</div>`;
  } else if (effectivelyEnabled && typeof window._pluginLoadError === 'function') {
    // Enabled and trusted, but it did not come up (plugin_loader.js records why).
    const failure = window._pluginLoadError(id);
    if (failure) {
      const msg = failure.module
        ? I18n.t('settings.community_plugins.status_load_failed_module', { module: failure.module })
        : failure.stage === 'export'
          ? I18n.t('settings.community_plugins.status_load_failed_no_class')
          : I18n.t('settings.community_plugins.status_load_failed', { error: failure.message });
      statusBadge = `<div class="settings-item-desc plugin-status-badge mod-warning plugin-load-error">${_escapeHtml(msg)}</div>`;
    }
  }
  return `
    <div class="settings-item settings-item--top">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-plugin-${safeId}-lbl">${safeName}</div>
        <div class="settings-item-desc" id="setting-community-plugin-${safeId}-ver">${verText}${authorText}</div>
        <div class="settings-item-desc" id="setting-community-plugin-${safeId}-desc">${safeDesc}</div>
        ${statusBadge}
      </div>
      <div class="settings-item-control settings-item-control--actions">
        ${retrustBtn}
        <button class="community-options-btn settings-icon-btn" data-plugin-id="${safeId}" title="Options" data-i18n-title="settings.community_plugins.opt_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">⚙</button>
        <button class="community-hotkeys-btn settings-icon-btn" data-plugin-id="${safeId}" title="Hotkeys" data-i18n-title="settings.community_plugins.hotkeys_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">+</button>
        ${funding ? `<button class="community-support-btn settings-icon-btn" data-funding-url="${_escapeHtml(funding)}" title="Support the author" data-i18n-title="settings.community_plugins.support_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">♥</button>` : ''}
        <button id="setting-community-plugin-${safeId}-uninstall" class="community-uninstall-btn settings-icon-btn settings-icon-btn--danger" data-plugin-id="${safeId}" title="Uninstall" data-i18n-title="settings.community_plugins.un_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">🗑</button>
        <label class="toggle settings-toggle-spaced"><input type="checkbox" data-plugin-id="${safeId}" aria-labelledby="setting-community-plugin-${safeId}-lbl" aria-describedby="setting-community-plugin-${safeId}-desc" ${effectivelyEnabled ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>`;
}

let _communityEnabledSet = new Set();
let _communityPluginsList = [];
let _communityStatusMap = {};
let _communityPanelRenderGen = 0;
const _uninstallingPluginIds = new Set();

async function _reconcileCommunityPlugins() {
  if (typeof _shutdownPlugins === 'function') await _shutdownPlugins();
  if (typeof _bootPlugins === 'function') await _bootPlugins(state.settings?.vault_path || '');
}

function _refreshCommunityOptionsButtons(listEl) {
  const tabs = window.__pluginApp?.setting?._tabs || [];
  for (const btn of listEl.querySelectorAll('.community-options-btn')) {
    const pid = btn.getAttribute('data-plugin-id');
    btn.disabled = !tabs.find(t => t.id === pid);
  }
}

async function _confirmCompatIfNeeded(manifest, compat) {
  if (!compat || (!compat.desktop_only && !(compat.unsupported_modules || []).length)) return true;
  if (typeof _confirmCatalogCompat === 'function') {
    return _confirmCatalogCompat({ name: manifest?.name || manifest?.id, compat }, manifest || {});
  }
  return true;
}

async function _handleCommunityToggle(cb, listEl) {
  const id = cb.getAttribute('data-plugin-id');
  if (!id) return;
  const manifest = _communityPluginsList.find(p => p.id === id);
  const status = _communityStatusMap[id];
  if (cb.checked) {
    // main.js changed since it was trusted: the toggle is not a review, so
    // it goes through the same "this changed" confirm as Re-trust.
    if (status?.trust_status === 'changed') {
      cb.checked = false;
      await _handleCommunityRetrust(id);
      return;
    }
    // No hash = nothing was reviewed: never trust whatever is on disk now.
    if (!status?.main_hash) {
      cb.checked = false;
      return;
    }
    if (!(await _confirmCompatIfNeeded(manifest, status?.compat))) {
      cb.checked = false;
      return;
    }
    _communityEnabledSet.add(id);
    if (state.activeVaultId) {
      try {
        await api.trustPlugin(state.activeVaultId, id, status.main_hash);
      } catch (err) {
        console.error('[settings] trustPlugin failed for', id, err);
        _communityEnabledSet.delete(id);
        cb.checked = false;
        if (typeof _routeError === 'function') _routeError(err);
        return;
      }
    }
    try {
      await api.setCommunityPlugins(Array.from(_communityEnabledSet));
      await _reconcileCommunityPlugins();
      window._getLoadedPlugin?.(id)?.onUserEnable?.();
    } catch (err) {
      console.error('[settings] enable plugin failed for', id, err);
    }
  } else {
    try {
      window._getLoadedPlugin?.(id)?.onUserDisable?.();
    } catch (err) {
      console.warn('[settings] onUserDisable threw for', id, err);
    }
    _communityEnabledSet.delete(id);
    try {
      await api.setCommunityPlugins(Array.from(_communityEnabledSet));
      await _reconcileCommunityPlugins();
    } catch (err) {
      console.error('[settings] disable plugin failed for', id, err);
    }
  }
  await _initCommunityPluginsPanel();
}

async function _handleCommunityRetrust(id) {
  const manifest = _communityPluginsList.find(p => p.id === id);
  const status = _communityStatusMap[id];
  if (!status?.main_hash) return;
  const msg = I18n.t('settings.community_plugins.retrust_confirm', {
    name: manifest?.name || id,
    id,
    hash: status.main_hash.slice(0, 12),
  });
  if (!window.confirm || (await window.confirm(msg)) !== true) return;
  if (!(await _confirmCompatIfNeeded(manifest, status.compat))) return;
  try {
    if (state.activeVaultId) {
      await api.trustPlugin(state.activeVaultId, id, status.main_hash);
    }
    _communityEnabledSet.add(id);
    await api.setCommunityPlugins(Array.from(_communityEnabledSet));
    await _reconcileCommunityPlugins();
  } catch (err) {
    console.error('[settings] re-trust failed for', id, err);
    if (typeof _routeError === 'function') _routeError(err);
  }
  await _initCommunityPluginsPanel();
}

async function _handleCommunityUninstall(id) {
  if (!id || _uninstallingPluginIds.has(id)) return;
  const manifest = _communityPluginsList.find(p => p.id === id);
  const name = manifest ? (manifest.name || id) : id;
  // Claimed before the await so a second click cannot open a second dialog.
  _uninstallingPluginIds.add(id);
  if (!window.confirm || (await window.confirm(
    I18n.t('settings.community_plugins.confirm_uninstall', { name }))) !== true) {
    _uninstallingPluginIds.delete(id);
    return;
  }
  try {
    await api.uninstallPlugin(id);
    if (state.activeVaultId && typeof api.revokePluginTrust === 'function') {
      await api.revokePluginTrust(state.activeVaultId, id).catch(err => {
        console.warn('[settings] revokePluginTrust failed for', id, err);
      });
    }
    _communityEnabledSet.delete(id);
    await api.setCommunityPlugins(Array.from(_communityEnabledSet));
    await _reconcileCommunityPlugins();
  } catch (err) {
    console.error('[settings] uninstall failed for', id, err);
    if (typeof _routeError === 'function') _routeError(err);
    return;
  } finally {
    _uninstallingPluginIds.delete(id);
  }
  await _initCommunityPluginsPanel();
}

function _bindCommunityListDelegation(listEl) {
  if (listEl.dataset.delegatedBound) return;
  listEl.dataset.delegatedBound = '1';
  listEl.addEventListener('change', (e) => {
    const cb = e.target.closest('input[data-plugin-id]');
    if (cb) _handleCommunityToggle(cb, listEl);
  });
  listEl.addEventListener('click', (e) => {
    const optBtn = e.target.closest('.community-options-btn');
    if (optBtn) {
      const pid = optBtn.getAttribute('data-plugin-id');
      const tabs = window.__pluginApp?.setting?._tabs || [];
      if (pid && tabs.find(t => t.id === pid) && typeof window.openSettings === 'function') {
        window.openSettings(`plugin:${pid}`);
      }
      return;
    }
    const hkBtn = e.target.closest('.community-hotkeys-btn');
    if (hkBtn) {
      _openPluginHotkeys(hkBtn.getAttribute('data-plugin-id') || '');
      return;
    }
    const supBtn = e.target.closest('.community-support-btn');
    if (supBtn) {
      const url = _pluginFundingUrl({ fundingUrl: supBtn.getAttribute('data-funding-url') });
      if (url) _openPluginFunding(url);
      return;
    }
    const retrustBtn = e.target.closest('.community-retrust-btn');
    if (retrustBtn) {
      _handleCommunityRetrust(retrustBtn.getAttribute('data-plugin-id') || '');
      return;
    }
    const unBtn = e.target.closest('.community-uninstall-btn');
    if (unBtn) {
      const id = unBtn.getAttribute('data-plugin-id')
        || unBtn.id.replace(/^setting-community-plugin-/, '').replace(/-uninstall$/, '');
      _handleCommunityUninstall(id);
    }
  });
}

async function _initCommunityPluginsPanel() {
  const listEl = $('community-plugins-list');
  if (!listEl) return;
  const emptyEl = $('community-plugins-empty');
  if (!window.__TAURI__) return;

  const gen = ++_communityPanelRenderGen;
  _bindCommunityListDelegation(listEl);

  let plugins = [];
  let enabledIds = [];
  let statuses = {};
  try {
    const results = await Promise.all([
      api.listPlugins().catch(err => { console.warn('[settings] listPlugins failed', err); return []; }),
      api.getCommunityPlugins().catch(err => { console.warn('[settings] getCommunityPlugins failed', err); return []; }),
      typeof api.listPluginStatuses === 'function'
        ? api.listPluginStatuses().catch(err => { console.warn('[settings] listPluginStatuses failed', err); return {}; })
        : Promise.resolve({}),
    ]);
    [plugins, enabledIds, statuses] = results;
  } catch (err) {
    console.warn('[settings] community plugins load failed', err);
  }
  if (gen !== _communityPanelRenderGen) return;

  if (!Array.isArray(plugins)) plugins = [];
  if (!Array.isArray(enabledIds)) enabledIds = [];
  if (!statuses || typeof statuses !== 'object') statuses = {};

  _communityPluginsList = plugins;
  _communityStatusMap = statuses;
  _communityEnabledSet = new Set(enabledIds);

  const currentDesc = $('setting-community-current-desc');
  if (currentDesc) {
    currentDesc.textContent = I18n.t('settings.community_plugins.current_desc', { count: plugins.length });
  }

  if (plugins.length === 0) {
    if (emptyEl) emptyEl.hidden = false;
    listEl.innerHTML = '';
  } else {
    if (emptyEl) emptyEl.hidden = true;
    listEl.innerHTML = plugins
      .map(p => _renderCommunityPluginRow(p, _communityEnabledSet.has(p.id), statuses[p.id]))
      .join('');
  }

  _refreshCommunityOptionsButtons(listEl);
  if (typeof _initPluginCatalogUi === 'function') {
    _initPluginCatalogUi(new Set(plugins.map(p => p.id)));
  }

  const searchInput = document.querySelector('#settings-content .settings-search-input');
  if (searchInput && !searchInput.dataset.bound) {
    searchInput.dataset.bound = '1';
    searchInput.addEventListener('input', () => {
      const q = searchInput.value.trim().toLowerCase();
      for (const row of listEl.querySelectorAll('.settings-item')) {
        row.style.display = !q || row.textContent.toLowerCase().includes(q) ? '' : 'none';
      }
    });
  }

  const installBtn = $('setting-community-install-btn');
  if (installBtn && !installBtn.dataset.bound) {
    installBtn.dataset.bound = '1';
    installBtn.addEventListener('click', async () => {
      let folder = null;
      const dialog = window.__TAURI__ && window.__TAURI__.dialog;
      if (dialog && typeof dialog.open === 'function') {
        folder = await dialog.open({ directory: true, multiple: false });
      } else {
        folder = window.prompt(I18n.t('settings.community_plugins.install_prompt'));
      }
      if (!folder || !String(folder).trim()) return;
      folder = String(folder).trim();
      const prevIds = new Set(_communityPluginsList.map(p => p.id));
      try {
        const installed = await api.installPlugin(folder);
        const confirmMsg = I18n.t('settings.community_plugins.folder_install_confirm', {
          name: installed.name || installed.id,
          id: installed.id,
          author: (installed.author && installed.author.trim()) || I18n.t('settings.community_plugins.default_author'),
          hash: (installed.main_hash || '').slice(0, 12),
        });
        const accepted = window.confirm && (await window.confirm(confirmMsg)) === true
          && await _confirmCompatIfNeeded(installed, installed.compat);
        if (!accepted) {
          if (!prevIds.has(installed.id)) {
            await api.uninstallPlugin(installed.id).catch(() => {});
          }
          showToast(I18n.t('settings.community_plugins.compat_declined', { name: installed.name || installed.id }));
          await _initCommunityPluginsPanel();
          return;
        }
        if (state.activeVaultId) {
          await api.trustPlugin(state.activeVaultId, installed.id, installed.main_hash || null);
          _communityEnabledSet.add(installed.id);
          await api.setCommunityPlugins(Array.from(_communityEnabledSet));
        }
        await _reconcileCommunityPlugins();
      } catch (err) {
        console.error('[settings] install failed for', folder, err);
        if (typeof _routeError === 'function') _routeError(err);
        return;
      }
      await _initCommunityPluginsPanel();
    });
  }

  const restrictedBtn = $('setting-community-restricted-btn');
  if (restrictedBtn && !restrictedBtn.dataset.bound) {
    restrictedBtn.dataset.bound = '1';
    restrictedBtn.addEventListener('click', async () => {
      try {
        await api.setCommunityPlugins([]);
        window.location.reload();
      } catch (err) {
        console.error('[settings] restricted mode failed', err);
      }
    });
  }
}
