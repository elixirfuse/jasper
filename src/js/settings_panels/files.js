/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/files.js
   Files settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.files = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-default-file-lbl" data-i18n-text="settings.files.default_file_label">Default file to open</div>
        <div class="settings-item-desc" id="setting-files-default-file-desc" data-i18n-text="settings.files.default_file_desc">Choose which file to open when the app starts.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-default-file" aria-labelledby="setting-files-default-file-lbl" aria-describedby="setting-files-default-file-desc">
          <option value="last" data-i18n-text="settings.files.default_file_last">Last opened</option>
          <option value="new_tab" data-i18n-text="settings.files.default_file_new">New tab</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-note-location-lbl" data-i18n-text="settings.files.note_location_label">Default location for new notes</div>
        <div class="settings-item-desc" id="setting-files-note-location-desc" data-i18n-text="settings.files.note_location_desc">Where newly created notes are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-note-location" aria-labelledby="setting-files-note-location-lbl" aria-describedby="setting-files-note-location-desc">
          <option value="vault" data-i18n-text="settings.files.loc_vault">Vault folder</option>
          <option value="current" data-i18n-text="settings.files.loc_current">Current file folder</option>
          <option value="specific" data-i18n-text="settings.files.loc_specific">Specific folder</option>
        </select>
      </div>
    </div>
    <div class="settings-item" id="note-folder-row" style="display:none">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-note-folder-lbl" data-i18n-text="settings.files.note_folder_label">Folder for new notes</div>
        <div class="settings-item-desc" id="setting-files-note-folder-desc" data-i18n-text="settings.files.note_folder_desc">Vault-relative folder used when location is "Specific folder".</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="note-folder-input" aria-labelledby="setting-files-note-folder-lbl" aria-describedby="setting-files-note-folder-desc" placeholder="Inbox" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-attachment-loc-lbl" data-i18n-text="settings.files.attachment_location_label">Default location for new attachments</div>
        <div class="settings-item-desc" id="setting-files-attachment-loc-desc" data-i18n-text="settings.files.attachment_location_desc">Where newly added attachments (pasted images, dragged files) are placed.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="attachment-location-select" aria-labelledby="setting-files-attachment-loc-lbl" aria-describedby="setting-files-attachment-loc-desc">
          <option value="vault" data-i18n-text="settings.files.loc_vault">Vault folder</option>
          <option value="current" data-i18n-text="settings.files.loc_current">Current file folder</option>
          <option value="subfolder" data-i18n-text="settings.files.loc_specific">Specific folder</option>
        </select>
      </div>
    </div>
    <div class="settings-item" id="attachment-subfolder-row" style="display:none">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-subfolder-lbl" data-i18n-text="settings.files.subfolder_label">Subfolder name</div>
        <div class="settings-item-desc" id="setting-files-subfolder-desc" data-i18n-text="settings.files.subfolder_desc">Vault-relative path used when location is "Specific folder".</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="attachment-subfolder-input" aria-labelledby="setting-files-subfolder-lbl" aria-describedby="setting-files-subfolder-desc" placeholder="attachments" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-attachment-format-lbl" data-i18n-text="settings.files.attachment_format_label">Attachment filename format</div>
        <div class="settings-item-desc" id="setting-files-attachment-format-desc" data-i18n-text="settings.files.attachment_format_desc">Template for new attachment names. <code>\${date}</code> expands to the paste timestamp.</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="attachment-format-input" aria-labelledby="setting-files-attachment-format-lbl" aria-describedby="setting-files-attachment-format-desc" placeholder="Pasted-\${date}.png" />
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.files.templates_section">Templates</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-template-folder-lbl" data-i18n-text="settings.files.template_folder_label">Template folder location</div>
        <div class="settings-item-desc" id="setting-files-template-folder-desc" data-i18n-text="settings.files.template_folder_desc">Files in this folder will be available as templates. Leave empty to disable.</div>
      </div>
      <div class="settings-item-control">
        <input type="text" class="settings-input" id="template-folder-input" aria-labelledby="setting-files-template-folder-lbl" aria-describedby="setting-files-template-folder-desc" placeholder="templates" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-new-note-template-lbl" data-i18n-text="settings.files.new_note_template_label">Default template for new notes</div>
        <div class="settings-item-desc" id="setting-files-new-note-template-desc" data-i18n-text="settings.files.new_note_template_desc">Applied to blank notes you create. Daily notes use their own template.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select settings-select--wide" id="new-note-template-select" aria-labelledby="setting-files-new-note-template-lbl" aria-describedby="setting-files-new-note-template-desc">
          <option value="" data-i18n-text="settings.files.new_note_template_none">None</option>
        </select>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.files.links_section">Links</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-link-format-lbl" data-i18n-text="settings.files.link_format_label">New link format</div>
        <div class="settings-item-desc" id="setting-files-link-format-desc" data-i18n-text="settings.files.link_format_desc">What links to insert when auto-generating internal links.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select settings-select--wide" id="setting-link-format" aria-labelledby="setting-files-link-format-lbl" aria-describedby="setting-files-link-format-desc">
          <option value="shortest" data-i18n-text="settings.files.link_shortest">Shortest path when possible</option>
          <option value="relative" data-i18n-text="settings.files.link_relative">Relative path from note</option>
          <option value="absolute" data-i18n-text="settings.files.link_absolute">Absolute path in vault</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-auto-update-links-lbl" data-i18n-text="settings.files.auto_update_links_label">Automatically update internal links</div>
        <div class="settings-item-desc" id="setting-files-auto-update-links-desc" data-i18n-text="settings.files.auto_update_links_desc">Turn off to be prompted to update links after renaming a file.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-update-links" aria-labelledby="setting-files-auto-update-links-lbl" aria-describedby="setting-files-auto-update-links-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-use-wikilinks-lbl" data-i18n-text="settings.files.use_wikilinks_label">Use [[Wikilinks]]</div>
        <div class="settings-item-desc" id="setting-files-use-wikilinks-desc" data-i18n-text="settings.files.use_wikilinks_desc">Auto-generate Wikilinks for [[links]] and ![[images]] instead of Markdown links.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-use-wikilinks" aria-labelledby="setting-files-use-wikilinks-lbl" aria-describedby="setting-files-use-wikilinks-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.files.trash_section">Trash</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-confirm-delete-lbl" data-i18n-text="settings.files.confirm_delete_label">Confirm before deleting files</div>
        <div class="settings-item-desc" id="setting-files-confirm-delete-desc" data-i18n-text="settings.files.confirm_delete_desc">Avoid accidentally deleting files.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-confirm-delete" aria-labelledby="setting-files-confirm-delete-lbl" aria-describedby="setting-files-confirm-delete-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-files-delete-mode-lbl" data-i18n-text="settings.files.delete_mode_label">Deleted files</div>
        <div class="settings-item-desc" id="setting-files-delete-mode-desc" data-i18n-text="settings.files.delete_mode_desc">What happens to a file after you delete it.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="delete-mode-select" aria-labelledby="setting-files-delete-mode-lbl" aria-describedby="setting-files-delete-mode-desc">
          <option value="system" data-i18n-text="settings.files.delete_system">Move to system trash</option>
          <option value="trash" data-i18n-text="settings.files.delete_trash">Move to .trash folder</option>
          <option value="permanent" data-i18n-text="settings.files.delete_permanent">Permanently delete</option>
        </select>
      </div>
    </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="excluded-files-lbl" data-i18n-text="settings.files.excluded_label">Excluded files</div>
          <div class="settings-item-desc" id="excluded-files-desc" data-i18n-text="settings.files.excluded_desc">One folder, file or * pattern per line. Left out of search, unlinked mentions and the graph.</div>
        </div>
        <div class="settings-item-control">
          <textarea class="settings-input" id="excluded-files-input" rows="3" spellcheck="false" aria-labelledby="excluded-files-lbl" aria-describedby="excluded-files-desc"></textarea>
        </div>
      </div>
      <div class="settings-group-heading" data-i18n-text="settings.files.recovery_section">File recovery</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="file-recovery-interval-lbl" data-i18n-text="settings.files.recovery_interval_label">Snapshot interval</div>
        <div class="settings-item-desc" id="file-recovery-interval-desc" data-i18n-text="settings.files.recovery_interval_desc">Minimum minutes between two snapshots of the same note. Snapshots stay on this device.</div>
      </div>
      <div class="settings-item-control">
        <input type="number" class="settings-input settings-input--narrow" id="file-recovery-interval" min="1" max="1440" value="5" aria-labelledby="file-recovery-interval-lbl" aria-describedby="file-recovery-interval-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="file-recovery-keep-lbl" data-i18n-text="settings.files.recovery_keep_label">History length</div>
        <div class="settings-item-desc" id="file-recovery-keep-desc" data-i18n-text="settings.files.recovery_keep_desc">Days to keep snapshots before they are removed.</div>
      </div>
      <div class="settings-item-control">
        <input type="number" class="settings-input settings-input--narrow" id="file-recovery-keep" min="1" max="365" value="7" aria-labelledby="file-recovery-keep-lbl" aria-describedby="file-recovery-keep-desc" />
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="file-recovery-view-lbl" data-i18n-text="settings.files.recovery_view_label">Snapshots</div>
        <div class="settings-item-desc" id="file-recovery-view-desc" data-i18n-text="settings.files.recovery_view_desc">Browse and restore saved snapshots, or clear all history for this vault.</div>
      </div>
      <div class="settings-item-control settings-item-control--row">
        <button class="settings-btn" id="file-recovery-view" data-i18n-text="file_recovery.view">View</button>
        <button class="settings-btn danger" id="file-recovery-clear" data-i18n-text="file_recovery.clear">Clear history</button>
      </div>
    </div>
  `;
