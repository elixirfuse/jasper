/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/editor.js
   Editor settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.editor = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Always focus new tabs</div>
        <div class="settings-item-desc">When you open a link in a new tab, switch to it immediately.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-always-focus-tabs" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default view for new tabs</div>
        <div class="settings-item-desc">The default view that a new Markdown tab gets opened in.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-default-view">
          <option value="editing">Editing view</option>
          <option value="reading">Reading view</option>
          <option value="source">Source mode</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default editing mode</div>
        <div class="settings-item-desc">The default editing mode a new tab will start with.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-edit-mode">
          <option value="live_preview">Live Preview</option>
          <option value="source">Source mode</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Show editing mode in status bar</div>
        <div class="settings-item-desc">Show the editing mode toggle in the status bar.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-show-edit-status" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Display</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Readable line length</div>
        <div class="settings-item-desc">Limit maximum line length.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-readable-lines" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Strict line breaks</div>
        <div class="settings-item-desc">Markdown specs ignore single line breaks in reading view.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-strict-breaks" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Properties in document</div>
        <div class="settings-item-desc">Choose how properties are displayed at the top of notes.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-properties-display">
          <option value="visible">Visible</option>
          <option value="source">Source</option>
          <option value="hidden">Hidden</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Fold heading</div>
        <div class="settings-item-desc">Lets you fold all content under a heading.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-fold-heading" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Fold indent</div>
        <div class="settings-item-desc">Lets you fold part of an indentation, such as lists.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-fold-indent" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Line numbers</div>
        <div class="settings-item-desc">Show line numbers in the gutter.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-line-numbers" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Indentation guides</div>
        <div class="settings-item-desc">Show vertical relationship lines between list items.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-indent-guides" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Behavior</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Spellcheck</div>
        <div class="settings-item-desc">Turn on the spellchecker.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-spellcheck" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Auto-pair brackets</div>
        <div class="settings-item-desc">Pair brackets and quotes automatically.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-pair" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Smart lists</div>
        <div class="settings-item-desc">Automatically set indentation and place list items correctly.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-smart-lists" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Convert pasted HTML to Markdown</div>
        <div class="settings-item-desc">Automatically convert HTML to Markdown when pasting from web pages.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-paste-html" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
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
  `;
