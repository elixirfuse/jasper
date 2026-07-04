/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/core_plugins.js
   Core Plugins settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS['core-plugins'] = `
    <input type="text" placeholder="Search plugins..." style="width:100%;margin-bottom:16px;padding:6px 10px" />
    ${[
      ['Audio recorder', 'Record audio notes and save them as attachments', false],
      ['Backlinks', 'Show links from other files to the current file', true],
      ['Bases', 'Create custom views that let you edit, sort, and filter files using their properties', true],
      ['Bookmarks', 'Save shortcuts to files, searches, headings, and graphs', true],
      ['Canvas', 'Arrange and connect notes on an infinite canvas', true],
      ['Command palette', 'Use Cmd/Ctrl+P and begin typing to invoke a command', true],
      ['Daily notes', 'Create or open today\'s daily note', true],
      ['File recovery', 'Restore recent snapshots to recover from accidental data loss', true],
      ['Files', 'Browse the files and folders in your vault', true],
      ['Footnotes view', 'Show a list of footnotes from the current note', false],
      ['Format converter', 'Convert Markdown from other apps to Jasper format', false],
      ['Graph view', 'Visualize the relationships between your notes', true],
      ['Note composer', 'Merge two notes or split one into two', true],
      ['Outgoing links', 'Show outgoing links and detect unlinked mentions', true],
      ['Outline', 'Show the table of contents for the current note', true],
      ['Page preview', 'Hover an internal link to preview its content', true],
      ['Properties view', 'Show the metadata for your files in the sidebar', false],
      ['Publish', 'Host your notes online as a website, wiki or documentation', false],
      ['Quick switcher', 'Jump to other files with your keyboard', true],
      ['Random note', 'Open a random note to rediscover or review', false],
      ['Search', 'Search for a keyword in all the notes', true],
      ['Slash commands', 'Trigger commands in the editor by using the forward slash key', false],
      ['Slides', 'Create a presentation by using \'---\' to separate slides', false],
      ['Sync', 'Synchronize your files through Jasper Sync', true],
      ['Tags view', 'Show a list of all tags and their number of occurrences', true],
      ['Templates', 'Insert template content from a folder of template files', true],
      ['Unique note creator', 'Create notes with unique timestamp prefixes', false],
      ['Web viewer', 'Open external links to web pages inside Jasper', false],
      ['Word count', 'Show word count in the status bar', true],
      ['Workspaces', 'Save and load workspace layouts', false],
    ].map(([name, desc, enabled]) => `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label">${name}</div>
          <div class="settings-item-desc">${desc}</div>
        </div>
        <div class="settings-item-control">
          <label class="toggle"><input type="checkbox" ${enabled ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>
    `).join('')}
  `;
