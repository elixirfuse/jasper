/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_ui_plugins.js
   Core and community plugin settings panel initialization.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Plugin enable-state panel init (TODO.md §11) ───────────────────────────

// Filter core plugin rows by name/description as the user types.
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

// Read core plugin states from disk, sync checkboxes, and wire change
// handlers so toggling a plugin persists the full map immediately. The
// static HTML's checked defaults are the Rust shipped defaults (so a
// first-open panel looks correct before the async call resolves).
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
  if (!window.__TAURI__) return; // headless test env — leave static defaults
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
      // Update the in-memory map and persist immediately (no debounce —
      // a toggle is an explicit user action, not a burst).
      states[id] = cb.checked;
      // Live-apply sidebar view gating (sidebar_views.js) without a restart.
      state.corePluginStates = Object.assign({}, states);
      if (typeof mountSidebarViews === 'function') mountSidebarViews();
      syncCorePluginUi();
      api.setCorePlugins(states).catch(err => {
        console.error('[settings] setCorePlugins failed', err);
      });
    });
  }
}

// Obsidian manifests carry `fundingUrl` as a URL string or a {label: url}
// map. Untrusted synced input: only an http(s) URL is accepted, so the
// support button can never carry a javascript:/file: target.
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

// Row "+" opens Hotkeys filtered to the plugin's commands (ids are
// "<pluginId>:<command>"), as in Obsidian.
function _openPluginHotkeys(pluginId) {
  selectSettingsTab('hotkeys');
  const filter = $('hotkeys-filter');
  if (filter) filter.value = pluginId + ':';
  if (typeof renderHotkeysPanel === 'function') renderHotkeysPanel(pluginId + ':');
}

// Row heart: hand the funding URL to the OS browser. Navigating the webview to
// an http(s) URL is intercepted by nav_policy.rs, which cancels the in-app load
// and opens the URL through tauri-plugin-opener.
function _openPluginFunding(url) {
  const a = document.createElement('a');
  a.href = url;
  a.rel = 'noopener noreferrer';
  a.click();
}

// Build one installed-plugin row. Manifest fields are untrusted synced input,
// so every value goes through _escapeHtml() before the innerHTML sink. Author
// comes from the plugin's own manifest; authored plugins that omit it fall
// back to "Jasper Developer" (default_author) rather than a foreign name.
function _renderCommunityPluginRow(p, checked) {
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
  return `
    <div class="settings-item settings-item--top">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-plugin-${safeId}-lbl">${safeName}</div>
        <div class="settings-item-desc" id="setting-community-plugin-${safeId}-ver">${verText}${authorText}</div>
        <div class="settings-item-desc" id="setting-community-plugin-${safeId}-desc">${safeDesc}</div>
      </div>
      <div class="settings-item-control settings-item-control--actions">
        <button class="community-options-btn settings-icon-btn" data-plugin-id="${safeId}" title="Options" data-i18n-title="settings.community_plugins.opt_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">⚙</button>
        <button class="community-hotkeys-btn settings-icon-btn" data-plugin-id="${safeId}" title="Hotkeys" data-i18n-title="settings.community_plugins.hotkeys_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">+</button>
        ${funding ? `<button class="community-support-btn settings-icon-btn" data-funding-url="${_escapeHtml(funding)}" title="Support the author" data-i18n-title="settings.community_plugins.support_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">♥</button>` : ''}
        <button id="setting-community-plugin-${safeId}-uninstall" class="community-uninstall-btn settings-icon-btn settings-icon-btn--danger" data-plugin-id="${safeId}" title="Uninstall" data-i18n-title="settings.community_plugins.un_title" aria-labelledby="setting-community-plugin-${safeId}-lbl">🗑</button>
        <label class="toggle settings-toggle-spaced"><input type="checkbox" data-plugin-id="${safeId}" aria-labelledby="setting-community-plugin-${safeId}-lbl" aria-describedby="setting-community-plugin-${safeId}-desc" ${checked ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>`;
}

// Render the installed community plugins from disk (api.listPlugins()), sync
// each toggle to the enabled-ids list (api.getCommunityPlugins()), and wire
// change handlers so toggling persists the full enabled-ids list.
let _communityEnabledSet = new Set();

async function _initCommunityPluginsPanel() {
  const listEl = $('community-plugins-list');
  if (!listEl) return; // shell not mounted
  const emptyEl = $('community-plugins-empty');

  // No Tauri runtime (headless test env) — leave the shell; the real render
  // needs a vault + api.listPlugins(), which the headless stub doesn't serve.
  if (!window.__TAURI__) return;

  let plugins = [];
  try {
    plugins = await api.listPlugins();
  } catch (err) {
    console.warn('[settings] listPlugins failed, showing empty', err);
  }
  let enabledIds = [];
  try {
    enabledIds = await api.getCommunityPlugins();
  } catch (err) {
    console.warn('[settings] getCommunityPlugins failed, assuming none enabled', err);
  }
  if (!Array.isArray(plugins)) plugins = [];
  if (!Array.isArray(enabledIds)) enabledIds = [];
  const enabledSet = new Set(enabledIds);
  // The install button binds once; it reads this so it sees the latest set.
  _communityEnabledSet = enabledSet;

  const currentDesc = $('setting-community-current-desc');
  if (currentDesc) {
    currentDesc.textContent = I18n.t('settings.community_plugins.current_desc', { count: plugins.length });
  }

  if (plugins.length === 0) {
    if (emptyEl) emptyEl.hidden = false;
    listEl.innerHTML = '';
  } else {
    if (emptyEl) emptyEl.hidden = true;
    listEl.innerHTML = plugins.map(p => _renderCommunityPluginRow(p, enabledSet.has(p.id))).join('');
  }

  const toggles = listEl.querySelectorAll('input[data-plugin-id]');
  for (const cb of toggles) {
    const id = cb.getAttribute('data-plugin-id');
    if (!id) continue;
    cb.addEventListener('change', async () => {
      if (cb.checked) {
        enabledSet.add(id);
        // Consent gate: enabling a community plugin records per-device trust
        // + main.js SHA-256 hash before reconciling live plugins.
        // A failed trust (main.js missing, vault mismatch) must not persist the
        // enable: an enabled-but-untrusted plugin is dead-but-ticked.
        if (state.activeVaultId) {
          try {
            await api.trustPlugin(state.activeVaultId, id);
          } catch (err) {
            console.error('[settings] trustPlugin failed for', id, err);
            enabledSet.delete(id);
            cb.checked = false;
            if (typeof _routeError === 'function') _routeError(err);
            return;
          }
        }
        try {
          await api.setCommunityPlugins(Array.from(enabledSet));
          await _reconcilePlugins();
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
        enabledSet.delete(id);
        try {
          await api.setCommunityPlugins(Array.from(enabledSet));
          await _reconcilePlugins();
        } catch (err) {
          console.error('[settings] disable plugin failed for', id, err);
        }
      }
      _refreshOptionsButtons();
    });
  }

  function _refreshOptionsButtons() {
    const tabs = window.__pluginApp?.setting?._tabs || [];
    for (const btn of listEl.querySelectorAll('.community-options-btn')) {
      const pid = btn.getAttribute('data-plugin-id');
      const hasTab = !!tabs.find(t => t.id === pid);
      btn.disabled = !hasTab;
      if (!btn.dataset.bound) {
        btn.dataset.bound = '1';
        btn.addEventListener('click', () => {
          const liveTabs = window.__pluginApp?.setting?._tabs || [];
          if (pid && liveTabs.find(t => t.id === pid) && typeof window.openSettings === 'function') {
            window.openSettings(pid);
          }
        });
      }
    }
  }
  _refreshOptionsButtons();
  if (typeof _initPluginCatalogUi === 'function') {
    _initPluginCatalogUi(new Set(plugins.map(p => p.id)));
  }

  listEl.querySelectorAll('.community-hotkeys-btn').forEach(btn => {
    btn.addEventListener('click', () => _openPluginHotkeys(btn.getAttribute('data-plugin-id') || ''));
  });
  listEl.querySelectorAll('.community-support-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      const url = _pluginFundingUrl({ fundingUrl: btn.getAttribute('data-funding-url') });
      if (url) _openPluginFunding(url);
    });
  });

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

  // Live-reconcile loaded plugins to the current enabled+trusted set (reuses
  // the boot loader's consent gate so a single install/uninstall doesn't need
  // a bespoke unload path). No-ops in the headless test env where _bootPlugins
  // is undefined.
  async function _reconcilePlugins() {
    if (typeof _shutdownPlugins === 'function') await _shutdownPlugins();
    if (typeof _bootPlugins === 'function') await _bootPlugins(state.settings?.vault_path || '');
  }

  // Uninstall: confirm, delete the folder, revoke per-device trust, drop from
  // enabled set, live-unload, re-render.
  for (const btn of listEl.querySelectorAll('.community-uninstall-btn')) {
    const id = btn.getAttribute('data-plugin-id')
      || btn.id.replace(/^setting-community-plugin-/, '').replace(/-uninstall$/, '');
    if (!id) continue;
    btn.addEventListener('click', async () => {
      const manifest = plugins.find(p => p.id === id);
      const name = manifest ? (manifest.name || id) : id;
      if (!window.confirm || !window.confirm(
        I18n.t('settings.community_plugins.confirm_uninstall', { name: name }))) return;
      try {
        await api.uninstallPlugin(id);
        if (state.activeVaultId && typeof api.revokePluginTrust === 'function') {
          await api.revokePluginTrust(state.activeVaultId, id).catch(err => {
            console.warn('[settings] revokePluginTrust failed for', id, err);
          });
        }
        enabledSet.delete(id);
        await api.setCommunityPlugins(Array.from(enabledSet));
        await _reconcilePlugins();
      } catch (err) {
        console.error('[settings] uninstall failed for', id, err);
        if (typeof _routeError === 'function') _routeError(err);
        return;
      }
      await _initCommunityPluginsPanel();
    });
  }

  // Install from folder: native picker -> copy into .jasper/plugins -> enable
  // + trust + live-load. Falls back to window.prompt when the Tauri dialog
  // plugin is unavailable (e.g. headless test env stubs it).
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
      try {
        const manifest = await api.installPlugin(folder);
        // Only persist as enabled once trust is recorded: a plugin in the
        // enabled set but missing from the trusted set is skipped on next boot
        // (consent gate), so enabling-before-trust leaves it dead-but-ticked.
        if (state.activeVaultId) {
          await api.trustPlugin(state.activeVaultId, manifest.id);
          _communityEnabledSet.add(manifest.id);
          await api.setCommunityPlugins(Array.from(_communityEnabledSet));
        }
        await _reconcilePlugins();
      } catch (err) {
        console.error('[settings] install failed for', folder, err);
        if (typeof _routeError === 'function') _routeError(err);
        return;
      }
      await _initCommunityPluginsPanel();
    });
  }

  // "Restricted mode" — disable every community plugin and reload so none load
  // on the next boot. Matches the reset-all-hotkeys button's immediate-action
  // pattern (no separate confirm modal; the button label is the affordance).
  // Clearing the enabled-ids list is the real gate: _bootPlugins only attempts
  // plugins present in community-plugins.json, so an empty list disables all
  // regardless of the per-device trust store.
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
