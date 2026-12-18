/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/core_plugins.js
   Core Plugins settings panel. The static HTML carries data-plugin-id
   attributes on each toggle; _initCorePluginsPanel() in settings_ui.js
   reads the live state from api.getCorePlugins() and wires persistence
   through api.setCorePlugins() on toggle change.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Plugin display entries. id must match CORE_PLUGIN_DEFAULTS in Rust
// (src-tauri/src/plugins.rs). The checked state in the HTML is the
// shipped default; _initCorePluginsPanel() overrides it from disk on
// panel open.
const CORE_PLUGIN_ENTRIES = [
  { id: 'audio-recorder',       name: 'Audio recorder',       desc: 'Record audio notes and save them as attachments' },
  { id: 'backlinks',            name: 'Backlinks',            desc: 'Show links from other files to the current file' },
  { id: 'bases',                name: 'Bases',                desc: 'Create custom views that let you edit, sort, and filter files using their properties' },
  { id: 'bookmarks',            name: 'Bookmarks',            desc: 'Save shortcuts to files, searches, headings, and graphs' },
  { id: 'canvas',               name: 'Canvas',               desc: 'Arrange and connect notes on an infinite canvas' },
  { id: 'command-palette',      name: 'Command palette',      desc: 'Use Cmd/Ctrl+P and begin typing to invoke a command' },
  { id: 'daily-notes',          name: 'Daily notes',          desc: 'Create or open today\'s daily note' },
  { id: 'file-recovery',        name: 'File recovery',        desc: 'Restore recent snapshots to recover from accidental data loss' },
  { id: 'files',                name: 'Files',                desc: 'Browse the files and folders in your vault' },
  { id: 'footnotes-view',       name: 'Footnotes view',       desc: 'Show a list of footnotes from the current note' },
  { id: 'format-converter',     name: 'Format converter',     desc: 'Convert Markdown from other apps to Jasper format' },
  { id: 'genui',                name: 'Generative UI blocks', desc: 'Draw openui code blocks in notes as cards, tables and labels' },
  { id: 'graph',                name: 'Graph view',           desc: 'Visualize the relationships between your notes' },
  { id: 'note-composer',        name: 'Note composer',        desc: 'Merge two notes or split one into two' },
  { id: 'outgoing-links',       name: 'Outgoing links',       desc: 'Show outgoing links from the current file' },
  { id: 'outline',              name: 'Outline',              desc: 'Show the table of contents for the current note' },
  { id: 'page-preview',         name: 'Page preview',         desc: 'Hover an internal link to preview its content' },
  { id: 'periodic-notes',       name: 'Periodic notes',       desc: 'Create and navigate daily, weekly, monthly, and quarterly notes' },
  { id: 'properties-view',      name: 'Properties view',      desc: 'Show the metadata for your files in the sidebar' },
  { id: 'publish',              name: 'Publish',              desc: 'Host your notes online as a website, wiki or documentation' },
  { id: 'quick-switcher',       name: 'Quick switcher',       desc: 'Jump to other files with your keyboard' },
  { id: 'random-note',          name: 'Random note',          desc: 'Open a random note to rediscover or review' },
  { id: 'search',               name: 'Search',               desc: 'Search for a keyword in all the notes' },
  { id: 'slash-commands',       name: 'Slash commands',       desc: 'Trigger commands in the editor by using the forward slash key' },
  { id: 'slides',               name: 'Slides',               desc: 'Create a presentation by using \'---\' to separate slides' },
  { id: 'sync',                 name: 'Sync',                 desc: 'Synchronize your files through Jasper Sync' },
  { id: 'tags-view',            name: 'Tags view',            desc: 'Show a list of all tags and their number of occurrences' },
  { id: 'templates',            name: 'Templates',            desc: 'Insert template content from a folder of template files' },
  { id: 'unique-note-creator',  name: 'Unique note creator',  desc: 'Create notes with unique timestamp prefixes' },
  { id: 'web-viewer',           name: 'Web viewer',           desc: 'Open external links to web pages inside Jasper' },
  { id: 'word-count',           name: 'Word count',           desc: 'Show word count in the status bar' },
  { id: 'workspaces',           name: 'Workspaces',           desc: 'Save and load workspace layouts' },
];

// Listed for Obsidian parity but nothing reads them yet, so no toggle is shown.
const CORE_PLUGIN_UNIMPLEMENTED = ['audio-recorder'];

// Build the static HTML. Checked state defaults to the Rust shipped
// default (same as CORE_PLUGIN_DEFAULTS) so a first-open panel looks
// correct before the async getCorePlugins() call resolves. Each toggle
// carries data-plugin-id so _initCorePluginsPanel() can find and wire it.
SETTINGS_PANELS['core-plugins'] = `
    <input type="text" class="settings-search-input" placeholder="Search plugins..." data-i18n-placeholder="settings.core_plugins.search_placeholder" />
    ${CORE_PLUGIN_ENTRIES.filter(e => !CORE_PLUGIN_UNIMPLEMENTED.includes(e.id)).map(e => {
      // Shipped defaults from Rust CORE_PLUGIN_DEFAULTS — keep in sync.
      const defaultsOn = [
        'backlinks','bases','bookmarks','canvas','command-palette','daily-notes',
        'file-recovery','files','graph','note-composer','outgoing-links','outline',
        'page-preview','periodic-notes','quick-switcher','search','sync','tags-view','templates','word-count'
      ];
      const checked = defaultsOn.includes(e.id) ? 'checked' : '';
      return `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="setting-core-plugin-${e.id}-lbl" data-i18n-text="settings.core_plugins.plugin_name.${e.id}">${e.name}</div>
          <div class="settings-item-desc" id="setting-core-plugin-${e.id}-desc" data-i18n-text="settings.core_plugins.plugin_desc.${e.id}">${e.desc}</div>
        </div>
        <div class="settings-item-control settings-item-control--actions">
          ${['note-composer', 'unique-note-creator', 'web-viewer', 'quick-switcher', 'backlinks', 'command-palette', 'genui'].includes(e.id)
            ? `<button type="button" class="core-plugin-options-btn settings-icon-btn" data-core-options-id="${e.id}" title="Options" data-i18n-title="settings.community_plugins.opt_title" aria-label="${e.name} options"><svg aria-hidden="true" viewBox="0 0 24 24"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg></button>`
            : ''}
          <label class="toggle"><input type="checkbox" data-plugin-id="${e.id}" aria-labelledby="setting-core-plugin-${e.id}-lbl" aria-describedby="setting-core-plugin-${e.id}-desc" ${checked} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>`;
    }).join('')}
  `;
