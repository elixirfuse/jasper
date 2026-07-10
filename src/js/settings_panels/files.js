/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/files.js
   Files settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.files = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default file to open</div>
        <div class="settings-item-desc">Choose which file to open when the app starts.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-default-file">
          <option value="last">Last opened</option>
          <option value="new_tab">New tab</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default location for new notes</div>
        <div class="settings-item-desc">Where newly created notes are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-note-location">
          <option value="vault">Vault folder</option>
          <option value="current">Current file folder</option>
          <option value="specific">Specific folder</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Default location for new attachments</div>
        <div class="settings-item-desc">Where newly added attachments (pasted images, dragged files) are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="attachment-location-select">
          <option value="vault">Vault folder</option>
          <option value="current">Current file folder</option>
          <option value="subfolder">Specific folder</option>
        </select>
      </div>
    </div>
    <div class="settings-item" id="attachment-subfolder-row" style="display:none">
      <div class="settings-item-info">
        <div class="settings-item-label">Subfolder name</div>
        <div class="settings-item-desc">Vault-relative path used when location is "Specific folder".</div>
      </div>
      <div class="settings-item-control">
        <input type="text" id="attachment-subfolder-input" placeholder="attachments" style="padding:6px 10px" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Attachment filename format</div>
        <div class="settings-item-desc">Template for new attachment names. <code>\${date}</code> expands to the paste timestamp.</div>
      </div>
      <div class="settings-item-control">
        <input type="text" id="attachment-format-input" placeholder="Pasted-\${date}.png" style="padding:6px 10px" />
      </div>
    </div>
    <div class="settings-group-heading">Links</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">New link format</div>
        <div class="settings-item-desc">What links to insert when auto-generating internal links.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-link-format" style="min-width:180px">
          <option value="shortest">Shortest path when possible</option>
          <option value="relative">Relative path from note</option>
          <option value="absolute">Absolute path in vault</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Automatically update internal links</div>
        <div class="settings-item-desc">Turn off to be prompted to update links after renaming a file.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-update-links" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Use [[Wikilinks]]</div>
        <div class="settings-item-desc">Auto-generate Wikilinks for [[links]] and ![[images]] instead of Markdown links.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-use-wikilinks" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading">Trash</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label">Confirm before deleting files</div>
        <div class="settings-item-desc">Avoid accidentally deleting files.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-confirm-delete" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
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
  `;
