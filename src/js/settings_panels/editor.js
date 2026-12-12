/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/editor.js
   Editor settings panel HTML content template.
   ═══════════════════════════════════════════════════════ */

'use strict';

SETTINGS_PANELS.editor = `
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-always-focus-lbl" data-i18n-text="settings.editor.always_focus_label">Always focus new tabs</div>
        <div class="settings-item-desc" id="setting-editor-always-focus-desc" data-i18n-text="settings.editor.always_focus_desc">When you open a link in a new tab, switch to it immediately.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-always-focus-tabs" aria-labelledby="setting-editor-always-focus-lbl" aria-describedby="setting-editor-always-focus-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-default-view-lbl" data-i18n-text="settings.editor.default_view_label">Default view for new tabs</div>
        <div class="settings-item-desc" id="setting-editor-default-view-desc" data-i18n-text="settings.editor.default_view_desc">The default view that a new Markdown tab gets opened in.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-default-view" aria-labelledby="setting-editor-default-view-lbl" aria-describedby="setting-editor-default-view-desc">
          <option value="editing" data-i18n-text="settings.editor.view_editing">Editing view</option>
          <option value="reading" data-i18n-text="settings.editor.view_reading">Reading view</option>
          <option value="source" data-i18n-text="settings.editor.view_source">Source mode</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-edit-mode-lbl" data-i18n-text="settings.editor.default_edit_label">Default editing mode</div>
        <div class="settings-item-desc" id="setting-editor-edit-mode-desc" data-i18n-text="settings.editor.default_edit_desc">The default editing mode a new tab will start with.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-edit-mode" aria-labelledby="setting-editor-edit-mode-lbl" aria-describedby="setting-editor-edit-mode-desc">
          <option value="live_preview" data-i18n-text="settings.editor.edit_preview">Live Preview</option>
          <option value="source" data-i18n-text="settings.editor.view_source">Source mode</option>
        </select>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.editor.display_section">Display</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-readable-lines-lbl" data-i18n-text="settings.editor.readable_line_label">Readable line length</div>
        <div class="settings-item-desc" id="setting-editor-readable-lines-desc" data-i18n-text="settings.editor.readable_line_desc">Limit maximum line length.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-readable-lines" aria-labelledby="setting-editor-readable-lines-lbl" aria-describedby="setting-editor-readable-lines-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-strict-breaks-lbl" data-i18n-text="settings.editor.strict_breaks_label">Strict line breaks</div>
        <div class="settings-item-desc" id="setting-editor-strict-breaks-desc" data-i18n-text="settings.editor.strict_breaks_desc">Markdown specs ignore single line breaks in reading view.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-strict-breaks" aria-labelledby="setting-editor-strict-breaks-lbl" aria-describedby="setting-editor-strict-breaks-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-properties-lbl" data-i18n-text="settings.editor.properties_label">Properties in document</div>
        <div class="settings-item-desc" id="setting-editor-properties-desc" data-i18n-text="settings.editor.properties_desc">Choose how properties are displayed at the top of notes.</div>
      </div>
      <div class="settings-item-control">
        <select class="settings-select" id="setting-properties-display" aria-labelledby="setting-editor-properties-lbl" aria-describedby="setting-editor-properties-desc">
          <option value="visible" data-i18n-text="settings.editor.properties_visible">Visible</option>
          <option value="source" data-i18n-text="settings.editor.properties_source">Source</option>
          <option value="hidden" data-i18n-text="settings.editor.properties_hidden">Hidden</option>
        </select>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-fold-heading-lbl" data-i18n-text="settings.editor.fold_heading_label">Fold heading</div>
        <div class="settings-item-desc" id="setting-editor-fold-heading-desc" data-i18n-text="settings.editor.fold_heading_desc">Lets you fold all content under a heading.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-fold-heading" aria-labelledby="setting-editor-fold-heading-lbl" aria-describedby="setting-editor-fold-heading-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-fold-indent-lbl" data-i18n-text="settings.editor.fold_indent_label">Fold indent</div>
        <div class="settings-item-desc" id="setting-editor-fold-indent-desc" data-i18n-text="settings.editor.fold_indent_desc">Lets you fold part of an indentation, such as lists.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-fold-indent" aria-labelledby="setting-editor-fold-indent-lbl" aria-describedby="setting-editor-fold-indent-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-line-numbers-lbl" data-i18n-text="settings.editor.line_numbers_label">Line numbers</div>
        <div class="settings-item-desc" id="setting-editor-line-numbers-desc" data-i18n-text="settings.editor.line_numbers_desc">Show line numbers in the gutter.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-line-numbers" aria-labelledby="setting-editor-line-numbers-lbl" aria-describedby="setting-editor-line-numbers-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-indent-guides-lbl" data-i18n-text="settings.editor.indent_guides_label">Indentation guides</div>
        <div class="settings-item-desc" id="setting-editor-indent-guides-desc" data-i18n-text="settings.editor.indent_guides_desc">Show vertical relationship lines between list items.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-indent-guides" aria-labelledby="setting-editor-indent-guides-lbl" aria-describedby="setting-editor-indent-guides-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.editor.behavior_section">Behavior</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-spellcheck-lbl" data-i18n-text="settings.editor.spellcheck_label">Spellcheck</div>
        <div class="settings-item-desc" id="setting-editor-spellcheck-desc" data-i18n-text="settings.editor.spellcheck_desc">Turn on the spellchecker.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-spellcheck" aria-labelledby="setting-editor-spellcheck-lbl" aria-describedby="setting-editor-spellcheck-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-auto-pair-lbl" data-i18n-text="settings.editor.auto_pair_label">Auto-pair brackets</div>
        <div class="settings-item-desc" id="setting-editor-auto-pair-desc" data-i18n-text="settings.editor.auto_pair_desc">Pair brackets and quotes automatically.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-auto-pair" aria-labelledby="setting-editor-auto-pair-lbl" aria-describedby="setting-editor-auto-pair-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-indent-tabs-lbl" data-i18n-text="settings.editor.indent_tabs_label">Indent using tabs</div>
        <div class="settings-item-desc" id="setting-indent-tabs-desc" data-i18n-text="settings.editor.indent_tabs_desc">Insert a tab character instead of spaces.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-indent-tabs" aria-labelledby="setting-indent-tabs-lbl" aria-describedby="setting-indent-tabs-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-rtl-content-lbl" data-i18n-text="settings.editor.rtl_content_label">Right-to-left notes</div>
        <div class="settings-item-desc" id="setting-rtl-content-desc" data-i18n-text="settings.editor.rtl_content_desc">Lay out note text right to left. A note can override this with a direction property.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-rtl-content" aria-labelledby="setting-rtl-content-lbl" aria-describedby="setting-rtl-content-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-smart-lists-lbl" data-i18n-text="settings.editor.smart_lists_label">Smart lists</div>
        <div class="settings-item-desc" id="setting-editor-smart-lists-desc" data-i18n-text="settings.editor.smart_lists_desc">Automatically set indentation and place list items correctly.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-smart-lists" aria-labelledby="setting-editor-smart-lists-lbl" aria-describedby="setting-editor-smart-lists-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-group-heading" data-i18n-text="settings.editor.advanced_section">Advanced</div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-paste-html-lbl" data-i18n-text="settings.editor.paste_html_label">Convert pasted HTML to Markdown</div>
        <div class="settings-item-desc" id="setting-editor-paste-html-desc" data-i18n-text="settings.editor.paste_html_desc">Automatically convert HTML to Markdown when pasting from web pages.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-paste-html" aria-labelledby="setting-editor-paste-html-lbl" aria-describedby="setting-editor-paste-html-desc" checked /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
    <div class="settings-item">
      <div class="settings-item-info">
        <div class="settings-item-label" id="setting-editor-vim-mode-lbl" data-i18n-text="settings.editor.vim_mode_label">Vim key bindings</div>
        <div class="settings-item-desc" id="setting-editor-vim-mode-desc" data-i18n-text="settings.editor.vim_mode_desc">Use Vim key bindings when editing.</div>
      </div>
      <div class="settings-item-control">
        <label class="toggle"><input type="checkbox" id="setting-vim-mode" aria-labelledby="setting-editor-vim-mode-lbl" aria-describedby="setting-editor-vim-mode-desc" /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>
  `;
