/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/community_plugins.js
   Community Plugins settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS['community-plugins'] = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Restricted mode</div>
        <div class="settings-item-desc">Restricted mode is off. Turn on to disable community plugins.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn">Turn on and reload</button>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Community plugins</div>
        <div class="settings-item-desc">Browse and install community plugins made by our amazing community.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn primary">Browse</button>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Current plugins</div>
        <div class="settings-item-desc">You currently have 9 plugins installed.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn">Check for updates</button>
      </div>
    </div>
    <div class="settings-group-heading">Installed plugins</div>
    <input type="text" placeholder="Search installed plugins..." style="width:100%;margin-bottom:12px;padding:6px 10px" />
    ${[
      ['Advanced Tables', '0.22.1', 'Tony Grosinger', 'Improved table navigation, formatting, manipulation, and formulas'],
      ['Dataview', '0.5.68', 'Michael Brenan', 'Complex data views for the data-obsessed'],
      ['Linter', '1.29.0', 'Victor Tao', 'Formats and styles your notes'],
      ['Paste URL into selection', '1.7.0', '', 'Paste URL "into" selected text'],
      ['Persistent Graph', '0.1.5', 'Sanqui', 'Adds commands to save and restore the positions of nodes on the global graph view'],
      ['Plugin Update Tracker', '1.7.0', '', 'Know when installed plugins have updates'],
      ['Scroll Offset', '1.0.4', 'Lijyze', 'Preserve minimum distances before and after cursor'],
      ['Smart Typography', '1.0.18', 'mgmeyers', 'Converts quotes to curly quotes, dashes to em dashes, and periods to ellipses'],
      ['Templater', '2.13.0', 'SilentVoid', 'Create and use templates'],
    ].map(([name, ver, author, desc]) => `
      <div class="settings-item" style="align-items:flex-start;padding:12px 0">
        <div class="settings-item-info">
          <div class="settings-item-label">${name}</div>
          <div class="settings-item-desc">Version: ${ver}${author ? ' · By ' + author : ''}</div>
          <div class="settings-item-desc">${desc}</div>
        </div>
        <div class="settings-item-control" style="display:flex;align-items:center;gap:4px;margin-top:4px">
          <button title="Options" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">⚙</button>
          <button title="Pin to ribbon" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">+</button>
          <button title="Favorite" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border)">♥</button>
          <button title="Uninstall" style="width:22px;height:22px;border-radius:3px;border:1px solid var(--border);color:var(--warning)">🗑</button>
          <label class="toggle" style="margin-left:4px"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>
    `).join('')}
  `;
