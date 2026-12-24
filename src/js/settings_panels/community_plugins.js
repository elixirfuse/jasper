/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/community_plugins.js
   Community Plugins settings panel shell.

   The installed-plugin rows are NOT hardcoded here: they are rendered at
   runtime by _initCommunityPluginsPanel() (settings_ui_plugins.js) from
   api.listPlugins() — the real plugins discovered under .jasper/plugins/.
   This file only supplies the static shell (restricted mode, the catalog
   browse/updates containers wired by plugin_catalog_ui.js, the list
   container, and the empty-state node). Each row's author is
   read from the plugin's own manifest (falling back to "Jasper Developer"
   for authored plugins that omit one), so no foreign author names appear.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Shell only. Rows are injected into #community-plugins-list by
// _initCommunityPluginsPanel(); #community-plugins-empty is shown when the
// vault has no installed community plugins.
SETTINGS_PANELS['community-plugins'] = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-restricted-lbl" data-i18n-text="settings.community_plugins.restricted_label">Restricted mode</div>
        <div class="settings-item-desc" id="setting-community-restricted-desc" data-i18n-text="settings.community_plugins.restricted_on">Restricted mode is on. Community plugins, plugin programs and custom CSS are blocked on this device.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-community-restricted-btn" disabled data-i18n-text="settings.community_plugins.unrestrict_btn" aria-describedby="setting-community-restricted-desc">Turn off and reload</button>
      </div>
    </div>
    <div id="community-unrestricted" hidden>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-plugins-lbl" data-i18n-text="settings.community_plugins.community_label">Community plugins</div>
        <div class="settings-item-desc" id="setting-community-plugins-desc" data-i18n-text="settings.community_plugins.community_desc">Browse and install community plugins made by our amazing community.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn primary" id="community-browse-btn" data-i18n-text="settings.community_plugins.browse_btn" aria-labelledby="setting-community-plugins-lbl" aria-describedby="setting-community-plugins-desc">Browse</button>
      </div>
    </div>
    <div id="community-catalog" hidden>
      <input type="text" class="settings-input settings-input--flex" id="community-catalog-search" placeholder="Search community plugins..." data-i18n-placeholder="settings.community_plugins.catalog_search_placeholder" />
      <div class="settings-item-desc" id="community-catalog-status" role="status"></div>
      <div id="community-catalog-results"></div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-current-lbl" data-i18n-text="settings.community_plugins.current_label">Current plugins</div>
        <div class="settings-item-desc" id="setting-community-current-desc"></div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="community-updates-btn" data-i18n-text="settings.community_plugins.updates_btn" aria-labelledby="setting-community-current-lbl" aria-describedby="setting-community-current-desc">Check for updates</button>
      </div>
    </div>
    <div id="community-updates" role="status"></div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-install-lbl" data-i18n-text="settings.community_plugins.install_label">Install from folder</div>
        <div class="settings-item-desc" id="setting-community-install-desc" data-i18n-text="settings.community_plugins.install_desc">Install a community plugin from a folder on this device.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-community-install-btn" data-i18n-text="settings.community_plugins.install_btn" data-i18n-title="settings.community_plugins.install_title" aria-labelledby="setting-community-install-lbl" aria-describedby="setting-community-install-desc">Install from folder</button>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.community_plugins.installed_heading">Installed plugins</div>
    <input type="text" class="settings-search-input" placeholder="Search installed plugins..." data-i18n-placeholder="settings.community_plugins.search_placeholder" />
    <div id="community-plugins-list"></div>
    <div id="community-plugins-empty" class="settings-item-desc" hidden data-i18n-text="settings.community_plugins.empty">No community plugins installed.</div>
    <div class="settings-group-heading" data-i18n-text="settings.community_plugins.conn_heading">Connections</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="plugin-connections-ask-lbl" data-i18n-text="settings.community_plugins.conn_ask_label">Ask before new connections</div>
        <div class="settings-item-desc" id="plugin-connections-ask-desc" data-i18n-text="settings.community_plugins.conn_ask_desc">Ask before a plugin first connects to an internet address. Connections to this computer and your local network always ask.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="plugin-connections-ask" disabled aria-labelledby="plugin-connections-ask-lbl" aria-describedby="plugin-connections-ask-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item-desc" data-i18n-text="settings.community_plugins.conn_note">Addresses plugins contacted since this vault was opened, and your saved choices. Plugins report their own name, so it is only a hint. A block applies to every plugin.</div>
    <div id="plugin-connections-list"></div>
    <div id="plugin-connections-truncated" class="settings-item-desc" hidden data-i18n-text="settings.community_plugins.conn_truncated">There were more addresses than this list can hold.</div>
    <div id="plugin-connections-empty" class="settings-item-desc" hidden data-i18n-text="settings.community_plugins.conn_empty">No plugin has contacted anything since this vault was opened.</div>
    <div class="settings-group-heading" data-i18n-text="settings.community_plugins.prog_heading">Programs</div>
    <div class="settings-item-desc" data-i18n-text="settings.community_plugins.prog_note">Programs plugins have run or been allowed to run on this device. Shells and interpreters give full access to your computer.</div>
    <div id="plugin-programs-list"></div>
    <div id="plugin-programs-empty" class="settings-item-desc" hidden data-i18n-text="settings.community_plugins.prog_empty">No plugin has run any program on this device.</div>
    </div>
  `;

// Keep the controls hidden until the owning session confirms the mode.
async function _initRestrictedMode(button, gen) {
  const vaultId = state.activeVaultId;
  const controls = $('community-unrestricted');
  controls.hidden = true;
  button.disabled = true;
  let restricted;
  try {
    restricted = await api.getRestrictedMode();
  } catch (err) {
    if (typeof _routeError === 'function') _routeError(err);
    return false;
  }
  if (gen !== _communityPanelRenderGen || !button.isConnected ||
      !vaultId || state.activeVaultId !== vaultId || typeof restricted !== 'boolean') return false;
  const setLabel = (el, key) => {
    el.dataset.i18nText = 'settings.community_plugins.' + key;
    el.textContent = I18n.t(el.dataset.i18nText);
  };
  setLabel($('setting-community-restricted-desc'), restricted ? 'restricted_on' : 'restricted_desc');
  setLabel(button, restricted ? 'unrestrict_btn' : 'restricted_btn');
  button.disabled = false;
  button.dataset.bound = '1';
  button.onclick = () => _changeRestrictedMode(button, vaultId, !restricted);
  controls.hidden = restricted;
  return !restricted;
}

async function _changeRestrictedMode(button, vaultId, restricted) {
  if (button.disabled || state.activeVaultId !== vaultId) return;
  button.disabled = true;
  let closed = false;
  try {
    if (typeof closePopouts === 'function' && !(await closePopouts())) return;
    closed = true;
    if (typeof flushAllDebouncedSaves === 'function') await flushAllDebouncedSaves();
    if (typeof _confirmDiscardUnsaved === 'function' && !(await _confirmDiscardUnsaved())) return;
    if (state.activeVaultId !== vaultId || (await api.setRestrictedMode(vaultId, restricted)) !== true) return;
    if (state.activeVaultId !== vaultId) return;
    if (typeof _runQuitHandlers === 'function') await _runQuitHandlers();
    if (typeof api.waitForPendingWrites === 'function') await api.waitForPendingWrites();
    closed = false;
    window.location.reload();
  } catch (err) {
    if (typeof _routeError === 'function') _routeError(err);
    console.error('[settings] restricted mode failed', err);
  } finally {
    if (closed && state.activeVaultId === vaultId && typeof reopenPopouts === 'function') reopenPopouts();
    button.disabled = false;
  }
}
