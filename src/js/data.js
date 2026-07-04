/* ═══════════════════════════════════════════════════════
   JASPER UI — data.js
   Sample data, command list, settings panel markup, app state,
   DOM helpers. Loaded first; everything below shares these globals.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Vault file tree — populated at startup from the Rust backend ──
// Shape: { type: 'file'|'folder', name, rel_path, depth, open? }
// 'open' is a UI-only expand flag added on load; not persisted.
let VAULT = [];

// ── Commands for command palette ────────────────────────
// Each entry has:
//   label    – display text shown in the palette
//   shortcut – optional keyboard hint shown on the right (a display string; the
//              live value is derived from state.hotkeys at palette-open time via
//              chordToDisplay when a bound chord exists)
//   id       – matches a case in handleAction(); null = not yet implemented
const COMMANDS = [
  { label: 'Create new note',          shortcut: '⌘N',  id: 'create-new-note' },
  { label: 'Open quick switcher',      shortcut: '⌘O',  id: 'open-quick-switcher' },
  { label: 'Open command palette',     shortcut: '⌘P',  id: 'open-command-palette' },
  { label: 'Open settings',            shortcut: '⌘,',  id: 'open-settings' },
  { label: 'Close tab',                shortcut: '⌘W',  id: 'close-tab' },
  { label: 'New tab',                  shortcut: '⌘T',  id: 'new-tab' },
  { label: 'Split right',              shortcut: '',    id: 'split-right' },
  { label: 'Split down',               shortcut: '',    id: 'split-down' },
  { label: 'Close pane',               shortcut: '⌘⇧W', id: 'close-pane' },
  { label: 'Toggle reading view',      shortcut: '⌘E',  id: 'toggle-reading-view' },
  { label: 'Toggle left sidebar',      shortcut: '',    id: 'toggle-left-sidebar' },
  { label: 'Open graph view',          shortcut: '',    id: 'open-graph-view' },
  { label: 'Open today\'s daily note', shortcut: '',    id: 'open-daily-note' },
  { label: 'Create new canvas',        shortcut: '',    id: 'create-canvas' },
  { label: 'Search in vault',          shortcut: '⌘⇧F', id: 'search-in-vault' },
  { label: 'Open file recovery',       shortcut: '',    id: null },
  { label: 'Export to PDF',            shortcut: '',    id: null },
  { label: 'Toggle bold',              shortcut: '⌘B',  id: 'toggle-bold' },
  { label: 'Toggle italic',            shortcut: '⌘I',  id: 'toggle-italic' },
  { label: 'Insert template',          shortcut: '',    id: null },
  { label: 'Fold all headings',        shortcut: '',    id: null },
  { label: 'Unfold all headings',      shortcut: '',    id: null },
  { label: 'Sort by modified time',    shortcut: '',    id: null },
];

// ── Settings panels content ────────────────────────────
const SETTINGS_PANELS = {
  general: `
    <div class="settings-group-heading">App</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">App version</div>
      </div>
      <div class="settings-item-control">
        <span style="color:var(--text-muted);font-size:13px">0.1.0</span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Installer version</div>
      </div>
      <div class="settings-item-control">
        <span style="color:var(--text-muted);font-size:13px">0.1.0</span>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Automatic updates</div>
        <div class="settings-item-desc">Automatically update Jasper when a new version is available</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Language</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Language</div>
        <div class="settings-item-desc">Change the display language. Requires a restart to take effect.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>English</option><option>Español</option><option>Français</option><option>Deutsch</option><option>日本語</option><option>中文</option></select>
      </div>
    </div>
    <div class="settings-group-heading">Account</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Jasper account</div>
        <div class="settings-item-desc">Log in or sign up for a Jasper account</div>
      </div>
      <div class="settings-item-control" style="display:flex;gap:8px">
        <button class="settings-btn">Log in</button>
        <button class="settings-btn">Sign up</button>
      </div>
    </div>
    <div class="settings-group-heading">Commercial license</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Commercial license</div>
        <div class="settings-item-desc">Activate or purchase a commercial license</div>
      </div>
      <div class="settings-item-control" style="display:flex;gap:8px">
        <button class="settings-btn">Activate</button>
        <button class="settings-btn primary">Purchase</button>
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Command line interface (CLI)</div>
        <div class="settings-item-desc">Run a local socket so the <code>jasper</code> command can open files, search, and run commands in this instance.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-cli-enabled" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Register CLI on PATH</div>
        <div class="settings-item-desc">Install a <code>jasper</code> launcher on your PATH (symlink on macOS/Linux) so it can be run from any terminal.</div>
      </div>
      <div class="settings-item-control">
        <button class="settings-btn" id="setting-register-cli">Register</button>
      </div>
    </div>
  `,

  editor: `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Always focus new tabs</div>
        <div class="settings-item-desc">When you open a link in a new tab, switch to it immediately.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default view for new tabs</div>
        <div class="settings-item-desc">The default view that a new Markdown tab gets opened in.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Editing view</option><option>Reading view</option><option>Source mode</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default editing mode</div>
        <div class="settings-item-desc">The default editing mode a new tab will start with.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Live Preview</option><option>Source mode</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show editing mode in status bar</div>
        <div class="settings-item-desc">Show the editing mode toggle in the status bar.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Display</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Readable line length</div>
        <div class="settings-item-desc">Limit maximum line length.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Strict line breaks</div>
        <div class="settings-item-desc">Markdown specs ignore single line breaks in reading view.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Properties in document</div>
        <div class="settings-item-desc">Choose how properties are displayed at the top of notes.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Visible</option><option>Source</option><option>Hidden</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Fold heading</div>
        <div class="settings-item-desc">Lets you fold all content under a heading.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Fold indent</div>
        <div class="settings-item-desc">Lets you fold part of an indentation, such as lists.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Line numbers</div>
        <div class="settings-item-desc">Show line numbers in the gutter.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Indentation guides</div>
        <div class="settings-item-desc">Show vertical relationship lines between list items.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Behavior</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Spellcheck</div>
        <div class="settings-item-desc">Turn on the spellchecker.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Auto-pair brackets</div>
        <div class="settings-item-desc">Pair brackets and quotes automatically.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Smart lists</div>
        <div class="settings-item-desc">Automatically set indentation and place list items correctly.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Convert pasted HTML to Markdown</div>
        <div class="settings-item-desc">Automatically convert HTML to Markdown when pasting from web pages.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Vim key bindings</div>
        <div class="settings-item-desc">Use Vim key bindings when editing.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-vim-mode" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `,

  files: `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default file to open</div>
        <div class="settings-item-desc">Choose which file to open when the app starts.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Last opened</option><option>New tab</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default location for new notes</div>
        <div class="settings-item-desc">Where newly created notes are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Vault folder</option><option>Current file folder</option><option>Specific folder</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default location for new attachments</div>
        <div class="settings-item-desc">Where newly added attachments are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Vault folder</option><option>Current file folder</option><option>Specific folder</option></select>
      </div>
    </div>
    <div class="settings-group-heading">Links</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">New link format</div>
        <div class="settings-item-desc">What links to insert when auto-generating internal links.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" style="min-width:180px"><option>Shortest path when possible</option><option>Relative path from note</option><option>Absolute path in vault</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Automatically update internal links</div>
        <div class="settings-item-desc">Turn off to be prompted to update links after renaming a file.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Use [[Wikilinks]]</div>
        <div class="settings-item-desc">Auto-generate Wikilinks for [[links]] and ![[images]] instead of Markdown links.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Trash</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Confirm before deleting files</div>
        <div class="settings-item-desc">Avoid accidentally deleting files.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Deleted files</div>
        <div class="settings-item-desc">What happens to a file after you delete it.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="delete-mode-select"><option value="system">Move to system trash</option><option value="trash">Move to .trash folder</option><option value="permanent">Permanently delete</option></select>
      </div>
    </div>
  `,

  appearance: `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Base color scheme</div>
        <div class="settings-item-desc">Choose Jasper's default color scheme.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select"><option>Adapt to system</option><option>Light</option><option>Dark</option></select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Accent color</div>
        <div class="settings-item-desc">Choose the accent color used throughout the app.</div>
      </div>
      <div class="settings-item-control" style="display:flex;align-items:center;gap:8px">
        <input type="color" id="accent-color-input" value="#7c3aed" style="width:32px;height:32px;border:none;background:none;cursor:pointer;padding:0" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Themes</div>
        <div class="settings-item-desc">Manage installed themes and browse community themes.</div>
      </div>
      <div class="settings-item-control" style="display:flex;gap:8px;align-items:center">
        <select class="settings-select"><option>Default</option></select>
        <button class="settings-btn primary">Manage</button>
      </div>
    </div>
    <div class="settings-group-heading">Interface</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Inline title</div>
        <div class="settings-item-desc">Display the filename as an editable title inline with the file contents.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show tab title bar</div>
        <div class="settings-item-desc">Display the header at the top of every tab.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show ribbon</div>
        <div class="settings-item-desc">Display vertical toolbar on the side of the window.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked id="toggle-ribbon-setting" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Font</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Font size</div>
        <div class="settings-item-desc">Font size in pixels that affects editing and reading views.</div>
      </div>
      <div class="settings-item-control">
        <input type="range" min="10" max="24" value="16" style="width:120px" id="font-size-slider" />
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Native menus</div>
        <div class="settings-item-desc">Menus throughout the app will match the operating system.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Hardware acceleration</div>
        <div class="settings-item-desc">Turns on Hardware Acceleration, which uses your GPU to make Jasper smoother.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `,

  hotkeys: `
    <div style="display:flex;align-items:center;gap:8px;margin-bottom:16px">
      <input type="text" id="hotkeys-filter" placeholder="Filter..." style="flex:1;padding:6px 10px" />
      <button class="settings-btn" id="hotkeys-reset-all" title="Restore all hotkeys to their defaults">Reset all</button>
    </div>
    <div id="hotkeys-panel"><!-- rows rendered dynamically by renderHotkeysPanel() --></div>
  `,

  keychain: `
    <div style="display:flex;align-items:center;justify-content:space-between;margin-bottom:16px">
      <span style="font-size:14px;font-weight:600">Secrets</span>
      <button class="settings-btn">+</button>
    </div>
    <div class="empty-state" style="background:var(--panel-bg);border-radius:6px;padding:24px;text-align:center">
      No secrets have been added. Secrets are used to store information like API keys and passwords that plugins can use.
    </div>
  `,

  'core-plugins': `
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
  `,

  'community-plugins': `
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
  `
};

// ── App state ──────────────────────────────────────────
const state = {
  activePanel: 'file-explorer',
  leftPanelOpen: true,
  settingsOpen: false,
  activeSettingsTab: 'general',
  // Workspace split-tree (EH-0013): panes (leaves), each holding a tab group.
  // Shape: { root: WorkspaceNode, activeLeafId, leftSidebar }. See workspace.js.
  // Replaces the old flat `tabs`/`activeTabId` fields — a tab now lives in
  // whichever leaf's `tabs` array holds it; `getActiveLeaf(state.workspace)`
  // resolves the currently-focused pane.
  workspace: createInitialWorkspace(),
  // Loaded from the Rust backend on startup (EH-0009).
  // Shape mirrors the Rust Settings struct: { vault_path, insider, ... } (global flags).
  settings: null,
  // Per-vault config (EH-0015 §2): the merged appearance+app map for the
  // currently-open vault. Loaded after a vault opens; hot-reloaded by the
  // `vault://config-changed` watcher event. null when no vault is open.
  // Shape: { accent_color: string, font_size: number, delete_mode: string, ... }.
  vaultConfig: null,
  // Vim keymap toggle (EH-0010). Persisted to localStorage['jasper.vim'].
  vimMode: false,
  // Hotkey registry (EH-0016). Shape: { commandId: [chord, ...] }. Seeded from
  // DEFAULT_HOTKEYS in hotkeys.js at startup, then merged with per-vault
  // overrides from .jasper/hotkeys.json when a vault opens. Hot-reloaded by the
  // `vault://hotkeys-changed` watcher event.
  hotkeys: {},
};

// ── DOM refs ────────────────────────────────────────────
const $  = id => document.getElementById(id);
const $$ = sel => document.querySelectorAll(sel);
