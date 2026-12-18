/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/core_plugin_options.js
   Sub-panels for core plugin options (Note Composer, Unique
   Note Creator, Web Viewer) + Clear Web Viewer Data modal.
   ═══════════════════════════════════════════════════════ */

'use strict';

const CORE_PLUGIN_OPTIONS_IDS = new Set(['note-composer', 'unique-note-creator', 'web-viewer', 'quick-switcher', 'backlinks', 'command-palette', 'genui']);

// Sub-panels that are a single default-on toggle.
const CORE_PLUGIN_TOGGLES = {
  'quick-switcher': {
    key: 'quick_switcher_show_attachments', i18n: 'quick_switcher.opt_attachments',
    label: 'Show attachments', desc: 'List images, PDFs and other files, not only notes.',
  },
  backlinks: {
    key: 'backlinks_unlinked', i18n: 'backlinks.opt_unlinked',
    label: 'Show unlinked mentions', desc: 'List notes that name the open note without linking to it.',
  },
};
const WV_LOCAL_OPTIONS_KEY = 'jasper.webviewer.options';
const WV_SEARCH_ENGINES = {
  duckduckgo: { name: 'DuckDuckGo', url: 'https://duckduckgo.com/?q=%s' },
  brave:      { name: 'Brave',      url: 'https://search.brave.com/search?q=%s' },
  bing:       { name: 'Bing',       url: 'https://www.bing.com/search?q=%s' },
  google:     { name: 'Google',     url: 'https://www.google.com/search?q=%s' },
  custom:     { name: 'Custom',     url: '' },
};

function getWebViewerLocalOptions() {
  try {
    const raw = localStorage.getItem(WV_LOCAL_OPTIONS_KEY);
    const parsed = raw ? JSON.parse(raw) : {};
    return {
      homepage: typeof parsed.homepage === 'string' ? parsed.homepage : '',
      searchEngine: WV_SEARCH_ENGINES[parsed.searchEngine] ? parsed.searchEngine : 'duckduckgo',
      customSearchEngine: typeof parsed.customSearchEngine === 'string' ? parsed.customSearchEngine : '',
    };
  } catch (_) {
    return { homepage: '', searchEngine: 'duckduckgo', customSearchEngine: '' };
  }
}

function saveWebViewerLocalOptions(opts) {
  try {
    localStorage.setItem(WV_LOCAL_OPTIONS_KEY, JSON.stringify({
      homepage: String(opts.homepage || ''),
      searchEngine: WV_SEARCH_ENGINES[opts.searchEngine] ? opts.searchEngine : 'duckduckgo',
      customSearchEngine: String(opts.customSearchEngine || ''),
    }));
  } catch (_) {}
}

function _coreOptHeaderHtml(pluginId) {
  const titleKey = `settings.core_plugins.plugin_name.${pluginId}`;
  return `
    <div class="settings-subpanel-header">
      <button type="button" class="settings-btn" id="core-plugin-back-btn" data-i18n-text="settings.core_plugins.back">&larr; Back</button>
      <div class="settings-group-heading settings-subpanel-title" data-i18n-text="${_escapeHtml(titleKey)}">${_escapeHtml(I18n.t(titleKey))}</div>
    </div>`;
}

function renderCorePluginOptionsPanel(pluginId, contentEl) {
  if (!contentEl || !CORE_PLUGIN_OPTIONS_IDS.has(pluginId)) return false;
  const vc = state.vaultConfig || {};
  const toggle = CORE_PLUGIN_TOGGLES[pluginId];

  if (toggle) {
    contentEl.innerHTML = _coreOptHeaderHtml(pluginId) + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="core-opt-toggle-lbl" data-i18n-text="${toggle.i18n}">${toggle.label}</div>
          <div class="settings-item-desc" data-i18n-text="${toggle.i18n}_desc">${toggle.desc}</div>
        </div>
        <div class="settings-item-control">
          <label class="toggle"><input type="checkbox" id="core-opt-toggle" aria-labelledby="core-opt-toggle-lbl" ${vc[toggle.key] !== false ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>`;
    $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
    $('core-opt-toggle')?.addEventListener('change', e => _setVaultConfigKey(toggle.key, e.target.checked));
  } else if (pluginId === 'command-palette') {
    _renderPinnedCommandOptions(contentEl);
  } else if (pluginId === 'note-composer') {
    const rep = ['link', 'embed', 'none'].includes(vc.note_composer_replacement) ? vc.note_composer_replacement : 'link';
    const tpl = typeof vc.note_composer_template === 'string' ? vc.note_composer_template : '';
    const ask = vc.note_composer_confirm_merge !== false;
    contentEl.innerHTML = _coreOptHeaderHtml(pluginId) + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="nc-opt-replacement-lbl" data-i18n-text="note_composer.opt_replacement">Text after extraction</div>
          <div class="settings-item-desc" data-i18n-text="note_composer.opt_replacement_desc">What to show in place of the selected text after extracting it.</div>
        </div>
        <div class="settings-item-control">
          <select class="settings-select settings-select--wide" id="nc-opt-replacement" aria-labelledby="nc-opt-replacement-lbl">
            <option value="link" data-i18n-text="note_composer.opt_replacement_link">Link to new file</option>
            <option value="embed" data-i18n-text="note_composer.opt_replacement_embed">Embed new file</option>
            <option value="none" data-i18n-text="note_composer.opt_replacement_none">None</option>
          </select>
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="nc-opt-template-lbl" data-i18n-text="note_composer.opt_template">Template file location</div>
          <div class="settings-item-desc" data-i18n-text="note_composer.opt_template_desc">Template file to use when merging or extracting ({{content}}, {{fromTitle}}, {{newTitle}}, {{date:FORMAT}}).</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="nc-opt-template" aria-labelledby="nc-opt-template-lbl" placeholder="Templates/Note.md" value="${_escapeHtml(tpl)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="nc-opt-confirm-lbl" data-i18n-text="note_composer.opt_confirm_merge">Confirm file merge</div>
          <div class="settings-item-desc" data-i18n-text="note_composer.opt_confirm_merge_desc">Prompt before merging two files.</div>
        </div>
        <div class="settings-item-control">
          <label class="toggle"><input type="checkbox" id="nc-opt-confirm" aria-labelledby="nc-opt-confirm-lbl" ${ask ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>`;
    $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
    const repEl = $('nc-opt-replacement');
    if (repEl) {
      repEl.value = rep;
      repEl.addEventListener('change', () => _setVaultConfigKey('note_composer_replacement', repEl.value));
    }
    const tplEl = $('nc-opt-template');
    if (tplEl) {
      tplEl.addEventListener('change', () => _setVaultConfigKey('note_composer_template', tplEl.value.trim()));
    }
    const confEl = $('nc-opt-confirm');
    if (confEl) {
      confEl.addEventListener('change', () => _setVaultConfigKey('note_composer_confirm_merge', confEl.checked));
    }
  } else if (pluginId === 'unique-note-creator') {
    const folder = typeof vc.unique_note_folder === 'string' ? vc.unique_note_folder : '';
    const tpl = typeof vc.unique_note_template === 'string' ? vc.unique_note_template : '';
    const fmt = (typeof vc.unique_note_format === 'string' && vc.unique_note_format) ? vc.unique_note_format : 'YYYYMMDDHHmm';
    const preview = typeof dtFormat === 'function' ? dtFormat(new Date(), fmt) : fmt;
    contentEl.innerHTML = _coreOptHeaderHtml(pluginId) + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="un-opt-folder-lbl" data-i18n-text="unique_note.opt_folder">New file location</div>
          <div class="settings-item-desc" data-i18n-text="unique_note.opt_folder_desc">The folder path to create the new unique note in.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="un-opt-folder" aria-labelledby="un-opt-folder-lbl" placeholder="Zettelkasten" value="${_escapeHtml(folder)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="un-opt-template-lbl" data-i18n-text="unique_note.opt_template">Template file location</div>
          <div class="settings-item-desc" data-i18n-text="unique_note.opt_template_desc">The file path to use as template.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="un-opt-template" aria-labelledby="un-opt-template-lbl" placeholder="Templates/Unique.md" value="${_escapeHtml(tpl)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="un-opt-format-lbl" data-i18n-text="unique_note.opt_format">Unique prefix format</div>
          <div class="settings-item-desc"><span data-i18n-text="unique_note.opt_format_preview">Your current syntax looks like this:</span> <b id="un-opt-format-preview">${_escapeHtml(preview)}</b></div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="un-opt-format" aria-labelledby="un-opt-format-lbl" placeholder="YYYYMMDDHHmm" value="${_escapeHtml(fmt)}" />
        </div>
      </div>`;
    $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
    $('un-opt-folder')?.addEventListener('change', e => _setVaultConfigKey('unique_note_folder', e.target.value.trim().replace(/^\/+|\/+$/g, '')));
    $('un-opt-template')?.addEventListener('change', e => _setVaultConfigKey('unique_note_template', e.target.value.trim().replace(/^\/+/, '')));
    const fmtEl = $('un-opt-format');
    const prevEl = $('un-opt-format-preview');
    fmtEl?.addEventListener('input', () => {
      const f = fmtEl.value.trim() || 'YYYYMMDDHHmm';
      if (prevEl && typeof dtFormat === 'function') prevEl.textContent = dtFormat(new Date(), f);
    });
    fmtEl?.addEventListener('change', () => {
      const f = fmtEl.value.trim() || 'YYYYMMDDHHmm';
      fmtEl.value = f;
      _setVaultConfigKey('unique_note_format', f);
    });
  } else if (pluginId === 'genui') {
    contentEl.innerHTML = _coreOptHeaderHtml(pluginId) + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" data-i18n-text="genui.opt_prompt">Prompt for agents</div>
          <div class="settings-item-desc" data-i18n-text="genui.opt_prompt_desc">Copy the instructions that teach an AI agent to write openui blocks Jasper can draw.</div>
        </div>
        <div class="settings-item-control">
          <button type="button" class="settings-btn" id="genui-opt-copy-prompt" data-i18n-text="genui.copy_prompt">Copy prompt</button>
        </div>
      </div>`;
    $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
    $('genui-opt-copy-prompt')?.addEventListener('click', async () => {
      try {
        await navigator.clipboard.writeText(await api.genuiSystemPrompt());
        showToast(I18n.t('genui.prompt_copied'));
      } catch (err) {
        console.warn('[genui] copy prompt failed:', err);
      }
    });
  } else if (pluginId === 'web-viewer') {
    const openExt = vc.webviewer_open_external_urls !== false;
    const mdFolder = typeof vc.webviewer_markdown_folder === 'string' ? vc.webviewer_markdown_folder : '';
    const localOpts = getWebViewerLocalOptions();
    contentEl.innerHTML = _coreOptHeaderHtml(pluginId) + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="wv-opt-open-ext-lbl" data-i18n-text="webviewer.opt_open_external">Open external links</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_open_external_desc">Open links in Jasper rather than the system default browser.</div>
        </div>
        <div class="settings-item-control">
          <label class="toggle"><input type="checkbox" id="wv-opt-open-ext" aria-labelledby="wv-opt-open-ext-lbl" ${openExt ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="wv-opt-homepage-lbl" data-i18n-text="webviewer.opt_homepage">Homepage</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_homepage_desc">What page to view when a web viewer is opened.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="wv-opt-homepage" aria-labelledby="wv-opt-homepage-lbl" placeholder="https://..." value="${_escapeHtml(localOpts.homepage)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="wv-opt-saved-folder-lbl" data-i18n-text="webviewer.opt_saved_folder">Saved page folder</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_saved_folder_desc">Websites saved as markdown will be placed here.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="wv-opt-saved-folder" aria-labelledby="wv-opt-saved-folder-lbl" placeholder="Clippings" value="${_escapeHtml(mdFolder)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="wv-opt-search-engine-lbl" data-i18n-text="webviewer.opt_search_engine">Search engine</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_search_engine_desc">Search engine used when searching from the address bar.</div>
        </div>
        <div class="settings-item-control">
          <select class="settings-select" id="wv-opt-search-engine" aria-labelledby="wv-opt-search-engine-lbl">
            <option value="duckduckgo">DuckDuckGo</option>
            <option value="brave">Brave</option>
            <option value="bing">Bing</option>
            <option value="google">Google</option>
            <option value="custom" data-i18n-text="webviewer.opt_search_custom">Custom</option>
          </select>
        </div>
      </div>
      <div class="settings-item" id="wv-opt-custom-row" style="${localOpts.searchEngine === 'custom' ? '' : 'display:none'}">
        <div class="settings-item-info">
          <div class="settings-item-label" id="wv-opt-custom-url-lbl" data-i18n-text="webviewer.opt_search_custom_url">Custom search engine</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_search_custom_url_desc">Use %s in place of the query.</div>
        </div>
        <div class="settings-item-control">
          <input type="text" class="settings-input" id="wv-opt-custom-url" aria-labelledby="wv-opt-custom-url-lbl" placeholder="https://duckduckgo.com/?q=%s" value="${_escapeHtml(localOpts.customSearchEngine)}" />
        </div>
      </div>
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" data-i18n-text="webviewer.opt_data">Web viewer data</div>
          <div class="settings-item-desc" data-i18n-text="webviewer.opt_data_desc">Clear saved web history, cookies, and browsing cache.</div>
        </div>
        <div class="settings-item-control">
          <button type="button" class="settings-btn danger" id="wv-opt-clear-data" data-i18n-text="webviewer.clear_data_btn">Clear web viewer data</button>
        </div>
      </div>`;
    $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
    $('wv-opt-open-ext')?.addEventListener('change', e => _setVaultConfigKey('webviewer_open_external_urls', e.target.checked));
    $('wv-opt-saved-folder')?.addEventListener('change', e => _setVaultConfigKey('webviewer_markdown_folder', e.target.value.trim().replace(/^\/+|\/+$/g, '')));
    $('wv-opt-homepage')?.addEventListener('change', e => {
      const next = getWebViewerLocalOptions();
      next.homepage = e.target.value.trim();
      saveWebViewerLocalOptions(next);
    });
    const engineSel = $('wv-opt-search-engine');
    const customRow = $('wv-opt-custom-row');
    const customInput = $('wv-opt-custom-url');
    if (engineSel) {
      engineSel.value = localOpts.searchEngine;
      engineSel.addEventListener('change', () => {
        const next = getWebViewerLocalOptions();
        next.searchEngine = engineSel.value;
        if (next.searchEngine === 'custom' && !next.customSearchEngine) {
          next.customSearchEngine = WV_SEARCH_ENGINES.duckduckgo.url;
          if (customInput) customInput.value = next.customSearchEngine;
        }
        if (customRow) customRow.style.display = next.searchEngine === 'custom' ? '' : 'none';
        saveWebViewerLocalOptions(next);
      });
    }
    customInput?.addEventListener('change', () => {
      const val = customInput.value.trim();
      if (!val.includes('%s')) {
        showToast(I18n.t('webviewer.invalid_search_url'));
        customInput.value = getWebViewerLocalOptions().customSearchEngine || WV_SEARCH_ENGINES.duckduckgo.url;
        return;
      }
      const next = getWebViewerLocalOptions();
      next.customSearchEngine = val;
      saveWebViewerLocalOptions(next);
    });
    $('wv-opt-clear-data')?.addEventListener('click', () => {
      if (typeof openWebViewerClearDataModal === 'function') openWebViewerClearDataModal();
    });
  }

  translateDOMTree(contentEl);
  return true;
}

let _wvClearPrevFocus = null;

function closeWebViewerClearDataModal() {
  const modal = $('wv-clear-data-modal');
  if (!modal || modal.classList.contains('hidden')) return;
  modal.classList.add('hidden');
  if (_wvClearPrevFocus && typeof _wvClearPrevFocus.focus === 'function') {
    _wvClearPrevFocus.focus();
  }
  _wvClearPrevFocus = null;
}

function openWebViewerClearDataModal() {
  let modal = $('wv-clear-data-modal');
  if (!modal) {
    modal = document.createElement('div');
    modal.id = 'wv-clear-data-modal';
    modal.className = 'modal-overlay hidden';
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    modal.setAttribute('aria-labelledby', 'wv-clear-data-title');
    modal.innerHTML = `
      <div class="confirm-dialog">
        <div class="confirm-dialog-title" id="wv-clear-data-title" data-i18n-text="webviewer.clear_data_title">Clear web viewer data</div>
        <label class="confirm-dialog-check">
          <input type="checkbox" id="wv-clear-browsing" checked />
          <span data-i18n-text="webviewer.clear_browsing">Cookies and cached web data</span>
        </label>
        <label class="confirm-dialog-check">
          <input type="checkbox" id="wv-clear-history" checked />
          <span data-i18n-text="webviewer.clear_history">Web history</span>
        </label>
        <div class="confirm-dialog-actions">
          <button type="button" class="settings-btn" id="wv-clear-cancel" data-i18n-text="generic.cancel">Cancel</button>
          <button type="button" class="settings-btn danger" id="wv-clear-confirm" data-i18n-text="webviewer.clear_confirm">Clear data</button>
        </div>
      </div>`;
    document.body.appendChild(modal);
    modal.addEventListener('click', e => { if (e.target === modal) closeWebViewerClearDataModal(); });
    $('wv-clear-cancel')?.addEventListener('click', () => closeWebViewerClearDataModal());
    $('wv-clear-confirm')?.addEventListener('click', async () => {
      const clearBrowsing = !!$('wv-clear-browsing')?.checked;
      const clearHist = !!$('wv-clear-history')?.checked;
      closeWebViewerClearDataModal();
      if (clearHist && typeof clearWebViewerHistory === 'function') clearWebViewerHistory();
      if (clearBrowsing && window.__TAURI__ && typeof api.webviewerClearData === 'function') {
        try { await api.webviewerClearData(); } catch (err) { console.warn('[webviewer] clearData failed', err); }
      }
      showToast(I18n.t('webviewer.data_cleared'));
    });
  }
  _wvClearPrevFocus = document.activeElement;
  translateDOMTree(modal);
  modal.classList.remove('hidden');
  setTimeout(() => $('wv-clear-cancel')?.focus(), 0);
}

function _renderPinnedCommandOptions(contentEl) {
  const commands = getAvailableCommands().filter(c => c.id);
  const label = id => commands.find(c => c.id === id)?.label || id;
  const pinned = _pinnedCommandIds();
  const rows = pinned.map(id => `
      <div class="settings-item">
        <div class="settings-item-info"><div class="settings-item-label">${_escapeHtml(label(id))}</div></div>
        <div class="settings-item-control">
          <button type="button" class="settings-btn" data-unpin="${_escapeHtml(id)}" data-i18n-text="command_palette.opt_unpin">Unpin</button>
        </div>
      </div>`).join('');
  const options = commands.filter(c => !pinned.includes(c.id))
    .map(c => `<option value="${_escapeHtml(c.id)}">${_escapeHtml(c.label)}</option>`).join('');
  contentEl.innerHTML = _coreOptHeaderHtml('command-palette') + rows + `
      <div class="settings-item">
        <div class="settings-item-info">
          <div class="settings-item-label" id="cp-opt-pin-lbl" data-i18n-text="command_palette.opt_pin">Pin a command</div>
          <div class="settings-item-desc" data-i18n-text="command_palette.opt_pin_desc">Pinned commands are listed first.</div>
        </div>
        <div class="settings-item-control">
          <select class="settings-select settings-select--wide" id="cp-opt-pin" aria-labelledby="cp-opt-pin-lbl"><option value=""></option>${options}</select>
        </div>
      </div>`;
  const save = next => {
    _setVaultConfigKey('pinned_commands', next);
    state.vaultConfig = Object.assign({}, state.vaultConfig, { pinned_commands: next });
    _renderPinnedCommandOptions(contentEl);
    translateDOMTree(contentEl);
  };
  $('core-plugin-back-btn')?.addEventListener('click', () => renderSettingsPanel('core-plugins'));
  $('cp-opt-pin')?.addEventListener('change', e => { if (e.target.value) save([...pinned, e.target.value]); });
  contentEl.querySelectorAll('[data-unpin]').forEach(btn =>
    btn.addEventListener('click', () => save(pinned.filter(id => id !== btn.dataset.unpin))));
}
