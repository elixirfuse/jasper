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
        <div class="settings-item-desc" id="setting-community-restricted-desc" data-i18n-text="settings.community_plugins.restricted_desc">Restricted mode is off. Turn on to disable community plugins.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-community-restricted-btn" data-i18n-text="settings.community_plugins.restricted_btn" aria-labelledby="setting-community-restricted-lbl" aria-describedby="setting-community-restricted-desc">Turn on and reload</button>
      </div>
    </div>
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
  `;
