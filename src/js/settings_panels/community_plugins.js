/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/community_plugins.js
   Community Plugins settings panel. The installed-plugin list below is
   statically rendered (community plugins are discovered via
   list_plugins, not from a hardcoded table); the toggle state for each
   installed plugin is wired by _initCommunityPluginsPanel() in
   settings_ui.js, which reads the enabled-ids list from
   api.getCommunityPlugins() and persists through
   api.setCommunityPlugins() on toggle change.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Static installed-plugin display entries (hardcoded exemplars for now).
// In a future bite, this list is rendered from api.listPlugins() so it
// reflects what's actually installed under .jasper/plugins/. The toggle
// state is still driven by getCommunityPlugins() / setCommunityPlugins().
const INSTALLED_PLUGIN_ENTRIES = [
  { id: 'advanced-tables',          name: 'Advanced Tables',          ver: '0.22.1', author: 'Tony Grosinger',  desc: 'Improved table navigation, formatting, manipulation, and formulas' },
  { id: 'dataview',                 name: 'Dataview',                 ver: '0.5.68', author: 'Michael Brenan',  desc: 'Complex data views for the data-obsessed' },
  { id: 'linter',                   name: 'Linter',                   ver: '1.29.0', author: 'Victor Tao',      desc: 'Formats and styles your notes' },
  { id: 'paste-url-into-selection', name: 'Paste URL into selection', ver: '1.7.0',  author: '',                desc: 'Paste URL "into" selected text' },
  { id: 'persistent-graph',         name: 'Persistent Graph',         ver: '0.1.5',  author: 'Sanqui',          desc: 'Adds commands to save and restore the positions of nodes on the global graph view' },
  { id: 'plugin-update-tracker',    name: 'Plugin Update Tracker',    ver: '1.7.0',  author: '',                desc: 'Know when installed plugins have updates' },
  { id: 'scroll-offset',            name: 'Scroll Offset',            ver: '1.0.4',  author: 'Lijyze',          desc: 'Preserve minimum distances before and after cursor' },
  { id: 'smart-typography',         name: 'Smart Typography',         ver: '1.0.18', author: 'mgmeyers',        desc: 'Converts quotes to curly quotes, dashes to em dashes, and periods to ellipses' },
  { id: 'templater',                name: 'Templater',                ver: '2.13.0', author: 'SilentVoid',      desc: 'Create and use templates' },
];

// Build the static HTML. Toggles carry data-plugin-id so
// _initCommunityPluginsPanel() can find and wire them.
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
        <button class="settings-btn primary" data-i18n-text="settings.community_plugins.browse_btn" aria-labelledby="setting-community-plugins-lbl" aria-describedby="setting-community-plugins-desc">Browse</button>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-community-current-lbl" data-i18n-text="settings.community_plugins.current_label">Current plugins</div>
        <div class="settings-item-desc" id="setting-community-current-desc">You currently have ${INSTALLED_PLUGIN_ENTRIES.length} plugins installed.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" data-i18n-text="settings.community_plugins.updates_btn" aria-labelledby="setting-community-current-lbl" aria-describedby="setting-community-current-desc">Check for updates</button>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.community_plugins.installed_heading">Installed plugins</div>
    <input type="text" placeholder="Search installed plugins..." data-i18n-placeholder="settings.community_plugins.search_placeholder" style="width:100%;margin-bottom:12px;padding:6px 10px" />
    ${INSTALLED_PLUGIN_ENTRIES.map(({ id, name, ver, author, desc }) => `
      <div class="settings-item" style="align-items:flex-start;padding:12px 0">
        <div class="settings-item-info">
          <div class="settings-item-label" id="setting-community-plugin-${id}-lbl">${name}</div>
          <div class="settings-item-desc" id="setting-community-plugin-${id}-ver">Version: ${ver}${author ? ' · By ' + author : ''}</div>
          <div class="settings-item-desc" id="setting-community-plugin-${id}-desc">${desc}</div>
        </div>
        <div class="settings-item-control" style="display:flex;align-items:center;gap:4px;margin-top:4px">
          <button title="Options" data-i18n-title="settings.community_plugins.opt_title" aria-labelledby="setting-community-plugin-${id}-lbl" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">⚙</button>
          <button title="Pin to ribbon" data-i18n-title="settings.community_plugins.pin_title" aria-labelledby="setting-community-plugin-${id}-lbl" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">+</button>
          <button title="Favorite" data-i18n-title="settings.community_plugins.fav_title" aria-labelledby="setting-community-plugin-${id}-lbl" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">♥</button>
          <button title="Uninstall" data-i18n-title="settings.community_plugins.un_title" aria-labelledby="setting-community-plugin-${id}-lbl" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border);color:var(--warning)">🗑</button>
          <label class="toggle" style="margin-left:4px"><input type="checkbox" data-plugin-id="${id}" aria-labelledby="setting-community-plugin-${id}-lbl" aria-describedby="setting-community-plugin-${id}-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>
    `).join('')}
  `;
