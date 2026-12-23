/* ═══════════════════════════════════════════════════════
   JASPER UI — publish_settings.js
   Manage Sites, Site Options, Folder Filters, and
   Customize Navigation drag-and-drop modal.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _renderPublishSitesSection() {
  const body = $('publish-modal-body');
  if (!body) return;
  const cfg = _pubState.config || { sites: [] };
  const sites = cfg.sites || [];
  const editing = _pubState.editingSiteId ? sites.find(s => s.id === _pubState.editingSiteId) : null;

  const listHtml = sites.length === 0
    ? `<div class="publish-list-sub">${_escapeHtml(I18n.t('publish.no_sites'))}</div>`
    : sites.map(s => `
      <div class="publish-list-item" data-site-id="${_escapeHtml(s.id)}">
        <div class="publish-list-meta">
          <strong>${_escapeHtml(s.name)} (${_escapeHtml(s.slug)})</strong>
          <span class="publish-list-sub">${_escapeHtml(s.outputDir || I18n.t('publish.no_output_dir'))}</span>
        </div>
        <div class="publish-toolbar-btns">
          <button type="button" class="publish-icon-btn" data-act="pick-dir">${_escapeHtml(I18n.t('publish.set_folder'))}</button>
          <button type="button" class="publish-icon-btn" data-act="edit">${_escapeHtml(I18n.t('publish.edit'))}</button>
          <button type="button" class="publish-icon-btn mod-cta" data-act="choose" ${s.outputDir ? '' : 'disabled'}>${_escapeHtml(I18n.t('publish.choose'))}</button>
          <button type="button" class="publish-icon-btn mod-danger" data-act="delete">${_escapeHtml(I18n.t('generic.delete'))}</button>
        </div>
      </div>`).join('');

  const pickedLabel = _pubState.pendingPickedDir
    ? _pubState.pendingPickedDir.path
    : I18n.t('publish.no_output_dir');

  body.innerHTML = `
    <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.your_sites'))}</div>
    ${listHtml}
    <div class="publish-section-heading">${_escapeHtml(editing ? I18n.t('publish.edit_site') : I18n.t('publish.create_site'))}</div>
    <div class="publish-form-grid">
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.site_name'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" id="pub-site-name" value="${_escapeHtml(editing ? editing.name : '')}" placeholder="${_escapeHtml(I18n.t('publish.site_name_placeholder'))}" /></div>
      </div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.site_id'))}</div><div class="publish-field-desc">${_escapeHtml(I18n.t('publish.site_id_desc'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" id="pub-site-slug" value="${_escapeHtml(editing ? editing.slug : '')}" placeholder="my-site" /></div>
      </div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.custom_domain'))}</div><div class="publish-field-desc">${_escapeHtml(I18n.t('publish.custom_domain_desc'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" id="pub-site-url" value="${_escapeHtml(editing ? editing.baseUrl : '')}" placeholder="https://notes.example.com" /></div>
      </div>
      ${editing ? '' : `
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.output_folder'))}</div><div class="publish-field-desc" id="pub-picked-dir-label">${_escapeHtml(pickedLabel)}</div></div>
        <div class="publish-field-ctrl"><button type="button" class="publish-icon-btn" id="pub-pick-new-dir">${_escapeHtml(I18n.t('vault.browse'))}</button></div>
      </div>`}
    </div>
    <div class="publish-footer">
      ${editing ? `<button type="button" class="publish-icon-btn" id="pub-cancel-edit">${_escapeHtml(I18n.t('generic.cancel'))}</button>` : ''}
      <button type="button" class="publish-icon-btn mod-cta" id="pub-save-site">${_escapeHtml(editing ? I18n.t('publish.save_changes') : I18n.t('generic.create'))}</button>
    </div>
  `;

  body.querySelectorAll('.publish-list-item').forEach(row => {
    const id = row.dataset.siteId;
    row.querySelector('[data-act="pick-dir"]')?.addEventListener('click', async () => {
      try {
        const picked = await api.publishPickOutputDir(id);
        if (picked) {
          _pubState.config = await api.publishGetConfig();
          _renderPublishSitesSection();
        }
      } catch (e) { _pubShowError(e.message || String(e)); }
    });
    row.querySelector('[data-act="choose"]')?.addEventListener('click', async () => {
      try {
        _pubState.config = await api.publishSetActiveSite(id);
        await showPublishSection('review');
      } catch (e) { _pubShowError(e.message || String(e)); }
    });
    row.querySelector('[data-act="edit"]')?.addEventListener('click', () => {
      _pubState.editingSiteId = id;
      _renderPublishSitesSection();
    });
    row.querySelector('[data-act="delete"]')?.addEventListener('click', async () => {
      try {
        _pubState.config = await api.publishDeleteSite(id);
        if (_pubState.editingSiteId === id) _pubState.editingSiteId = null;
        _renderPublishSitesSection();
      } catch (e) { _pubShowError(e.message || String(e)); }
    });
  });

  $('pub-pick-new-dir')?.addEventListener('click', async () => {
    try {
      const picked = await api.publishPickOutputDir(null);
      if (picked) {
        _pubState.pendingPickedDir = picked;
        const lbl = $('pub-picked-dir-label');
        if (lbl) lbl.textContent = picked.path;
      }
    } catch (e) { _pubShowError(e.message || String(e)); }
  });

  $('pub-cancel-edit')?.addEventListener('click', () => {
    _pubState.editingSiteId = null;
    _renderPublishSitesSection();
  });

  $('pub-save-site')?.addEventListener('click', async () => {
    const name = ($('pub-site-name')?.value || '').trim();
    const slug = ($('pub-site-slug')?.value || '').trim().toLowerCase();
    const baseUrl = ($('pub-site-url')?.value || '').trim();
    try {
      if (editing) {
        _pubState.config = await api.publishUpdateSite(editing.id, name, slug, baseUrl);
        _pubState.editingSiteId = null;
        _renderPublishSitesSection();
      } else {
        _pubState.config = await api.publishCreateSite(name, slug, baseUrl);
        _pubState.pendingPickedDir = null;
        await showPublishSection('review');
      }
    } catch (e) { _pubShowError(e.message || String(e)); }
  });
}

function _renderPublishOptionsSection() {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body || !site) return;
  const kept = _pubState.optionsDraft && _pubState.optionsDraft.siteId === site.id
    ? _pubState.optionsDraft.options : null;
  const draft = JSON.parse(JSON.stringify(kept || site.options || {}));

  const toggleRow = (key, label, desc) => `
    <div class="publish-field-row">
      <div class="publish-field-info">
        <div class="publish-field-label">${_escapeHtml(label)}</div>
        <div class="publish-field-desc">${_escapeHtml(desc)}</div>
      </div>
      <div class="publish-field-ctrl">
        <label class="toggle"><input type="checkbox" data-opt="${key}" ${draft[key] ? 'checked' : ''} /><span class="toggle-track"></span><span class="toggle-knob"></span></label>
      </div>
    </div>`;

  body.innerHTML = `
    <div class="publish-form-grid">
      <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.opt_general'))}</div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.site_name'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" data-opt-str="siteName" value="${_escapeHtml(draft.siteName || '')}" /></div>
      </div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.home_page_file'))}</div><div class="publish-field-desc">${_escapeHtml(I18n.t('publish.home_page_desc'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" data-opt-str="indexFile" value="${_escapeHtml(draft.indexFile || '')}" placeholder="Home.md" /></div>
      </div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.logo'))}</div><div class="publish-field-desc">${_escapeHtml(I18n.t('publish.logo_desc'))}</div></div>
        <div class="publish-field-ctrl"><input type="text" class="publish-input" data-opt-str="logo" value="${_escapeHtml(draft.logo || '')}" placeholder="assets/logo.png" /></div>
      </div>
      ${toggleRow('noindex', I18n.t('publish.noindex'), I18n.t('publish.noindex_desc'))}
      <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.opt_appearance'))}</div>
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.theme'))}</div></div>
        <div class="publish-field-ctrl">
          <select class="settings-select" id="pub-opt-theme">
            <option value="system" ${draft.defaultTheme === 'system' ? 'selected' : ''}>${_escapeHtml(I18n.t('publish.theme_system'))}</option>
            <option value="dark" ${draft.defaultTheme === 'dark' ? 'selected' : ''}>${_escapeHtml(I18n.t('publish.theme_dark'))}</option>
            <option value="light" ${draft.defaultTheme === 'light' ? 'selected' : ''}>${_escapeHtml(I18n.t('publish.theme_light'))}</option>
          </select>
        </div>
      </div>
      ${toggleRow('showThemeToggle', I18n.t('publish.show_theme_toggle'), I18n.t('publish.show_theme_toggle_desc'))}
      <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.opt_reading'))}</div>
      ${toggleRow('showHoverPreview', I18n.t('publish.hover_preview'), I18n.t('publish.hover_preview_desc'))}
      ${toggleRow('hideTitle', I18n.t('publish.hide_title'), I18n.t('publish.hide_title_desc'))}
      ${toggleRow('readableLineLength', I18n.t('publish.readable_line_length'), I18n.t('publish.readable_line_length_desc'))}
      ${toggleRow('strictLineBreaks', I18n.t('publish.strict_line_breaks'), I18n.t('publish.strict_line_breaks_desc'))}
      ${toggleRow('slidingWindowMode', I18n.t('publish.sliding_window'), I18n.t('publish.sliding_window_desc'))}
      <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.opt_components'))}</div>
      ${toggleRow('showNavigation', I18n.t('publish.show_navigation'), I18n.t('publish.show_navigation_desc'))}
      <div class="publish-field-row">
        <div class="publish-field-info"><div class="publish-field-label">${_escapeHtml(I18n.t('publish.customize_navigation'))}</div></div>
        <div class="publish-field-ctrl"><button type="button" class="publish-icon-btn" id="pub-btn-nav-custom">${_escapeHtml(I18n.t('publish.manage'))}</button></div>
      </div>
      ${toggleRow('showSearch', I18n.t('publish.show_search'), I18n.t('publish.show_search_desc'))}
      ${toggleRow('showGraph', I18n.t('publish.show_graph'), I18n.t('publish.show_graph_desc'))}
      ${toggleRow('showOutline', I18n.t('publish.show_outline'), I18n.t('publish.show_outline_desc'))}
      ${toggleRow('showBacklinks', I18n.t('publish.show_backlinks'), I18n.t('publish.show_backlinks_desc'))}
    </div>
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn" id="pub-opt-back">${_escapeHtml(I18n.t('publish.back'))}</button>
      <button type="button" class="publish-icon-btn mod-cta" id="pub-opt-save">${_escapeHtml(I18n.t('publish.save_site_settings'))}</button>
    </div>
  `;

  const readForm = () => {
    body.querySelectorAll('input[data-opt]').forEach(el => { draft[el.dataset.opt] = !!el.checked; });
    body.querySelectorAll('input[data-opt-str]').forEach(el => { draft[el.dataset.optStr] = el.value.trim(); });
    const themeSel = $('pub-opt-theme');
    if (themeSel) draft.defaultTheme = themeSel.value;
  };

  $('pub-opt-back')?.addEventListener('click', () => {
    _pubState.optionsDraft = null;
    showPublishSection('review');
  });
  $('pub-btn-nav-custom')?.addEventListener('click', () => {
    readForm();
    _pubState.optionsDraft = { siteId: site.id, options: draft }; // Back and Save there return here
    showPublishSection('nav');
  });
  $('pub-opt-save')?.addEventListener('click', async () => {
    readForm();
    try {
      _pubState.config = await api.publishSaveOptions(site.id, draft);
      _pubState.optionsDraft = null;
      showToast(I18n.t('publish.options_saved'));
      await showPublishSection('review');
    } catch (e) { _pubShowError(e.message || String(e)); }
  });
}

function _renderPublishFiltersSection() {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body || !site) return;
  const inc = (site.includedFolders || []).slice();
  const exc = (site.excludedFolders || []).slice();
  const folders = VAULT.filter(v => v.type === 'folder').map(v => v.rel_path);

  const renderChips = (list, kind) => list.length === 0
    ? `<div class="publish-list-sub">${_escapeHtml(I18n.t('publish.no_folders'))}</div>`
    : list.map(f => `
      <div class="publish-list-item">
        <span>${_escapeHtml(f)}</span>
        <button type="button" class="publish-link-btn" data-rm="${kind}" data-val="${_escapeHtml(f)}">${_escapeHtml(I18n.t('publish.remove'))}</button>
      </div>`).join('');

  body.innerHTML = `
    <datalist id="pub-vault-folders">${folders.map(f => `<option value="${_escapeHtml(f)}"></option>`).join('')}</datalist>
    <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.included_folders'))}</div>
    <div class="publish-list-sub">${_escapeHtml(I18n.t('publish.included_folders_desc'))}</div>
    <div class="publish-filter-row">
      <input type="text" class="publish-input" id="pub-inc-input" list="pub-vault-folders" placeholder="Public/Docs" />
      <button type="button" class="publish-icon-btn" id="pub-inc-add">${_escapeHtml(I18n.t('publish.add'))}</button>
    </div>
    ${renderChips(inc, 'inc')}
    <div class="publish-section-heading">${_escapeHtml(I18n.t('publish.excluded_folders'))}</div>
    <div class="publish-list-sub">${_escapeHtml(I18n.t('publish.excluded_folders_desc'))}</div>
    <div class="publish-filter-row">
      <input type="text" class="publish-input" id="pub-exc-input" list="pub-vault-folders" placeholder="Private" />
      <button type="button" class="publish-icon-btn" id="pub-exc-add">${_escapeHtml(I18n.t('publish.add'))}</button>
    </div>
    ${renderChips(exc, 'exc')}
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn mod-cta" id="pub-flt-done">${_escapeHtml(I18n.t('publish.done'))}</button>
    </div>
  `;

  const saveFilters = async () => {
    try {
      _pubState.config = await api.publishSetFilters(site.id, inc, exc);
      _renderPublishFiltersSection();
    } catch (e) { _pubShowError(e.message || String(e)); }
  };

  $('pub-inc-add')?.addEventListener('click', () => {
    const val = ($('pub-inc-input')?.value || '').trim().replace(/^\/+|\/+$/g, '');
    if (val && !inc.includes(val)) { inc.push(val); saveFilters(); }
  });
  $('pub-exc-add')?.addEventListener('click', () => {
    const val = ($('pub-exc-input')?.value || '').trim().replace(/^\/+|\/+$/g, '');
    if (val && !exc.includes(val)) { exc.push(val); saveFilters(); }
  });
  body.querySelectorAll('[data-rm]').forEach(btn => {
    btn.addEventListener('click', () => {
      const val = btn.dataset.val;
      if (btn.dataset.rm === 'inc') {
        const idx = inc.indexOf(val); if (idx >= 0) inc.splice(idx, 1);
      } else {
        const idx = exc.indexOf(val); if (idx >= 0) exc.splice(idx, 1);
      }
      saveFilters();
    });
  });
  $('pub-flt-done')?.addEventListener('click', () => showPublishSection('review'));
}

async function _renderPublishNavSection() {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body || !site) return;

  if (!_pubState.diffItems.length) {
    try {
      const scan = await api.publishScanChanges(site.id);
      _pubState.diffItems = (scan && scan.items) || [];
    } catch (_) {}
  }

  const publishedPaths = _pubState.diffItems
    .filter(i => i.isNote && (i.status === 'to-delete' || i.status === 'changed'))
    .map(i => i.path);
  const opts = JSON.parse(JSON.stringify(site.options || {}));
  let order = Array.isArray(opts.navigationOrder) ? opts.navigationOrder.slice() : [];
  let hidden = new Set(Array.isArray(opts.navigationHiddenItems) ? opts.navigationHiddenItems : []);
  let showHidden = true;

  const renderList = () => {
    const items = publishedPaths.slice().sort((a, b) => {
      const ia = order.indexOf(a);
      const ib = order.indexOf(b);
      if (ia !== -1 && ib !== -1) return ia - ib;
      if (ia !== -1) return -1;
      if (ib !== -1) return 1;
      return a.localeCompare(b);
    });
    const host = $('pub-nav-list');
    if (!host) return;
    host.innerHTML = '';
    for (const path of items) {
      const isHidden = hidden.has(path);
      if (isHidden && !showHidden) continue;
      const row = document.createElement('div');
      row.className = 'publish-nav-item' + (isHidden ? ' is-hidden-nav' : '');
      row.draggable = true;
      row.dataset.path = path;
      row.innerHTML = `<span class="publish-tree-name">${_escapeHtml(path)}</span><button type="button" class="publish-link-btn" data-toggle-hide>${_escapeHtml(isHidden ? I18n.t('publish.show_item') : I18n.t('publish.hide_item'))}</button>`;

      row.querySelector('[data-toggle-hide]').addEventListener('click', () => {
        if (hidden.has(path)) hidden.delete(path); else hidden.add(path);
        renderList();
      });
      row.addEventListener('dragstart', e => {
        e.dataTransfer.setData('text/plain', path);
      });
      row.addEventListener('dragover', e => { e.preventDefault(); row.classList.add('is-drag-over'); });
      row.addEventListener('dragleave', () => row.classList.remove('is-drag-over'));
      row.addEventListener('drop', e => {
        e.preventDefault();
        row.classList.remove('is-drag-over');
        const dragged = e.dataTransfer.getData('text/plain');
        if (!dragged || dragged === path) return;
        const cur = items.slice();
        const fromIdx = cur.indexOf(dragged);
        const toIdx = cur.indexOf(path);
        if (fromIdx < 0 || toIdx < 0) return;
        cur.splice(fromIdx, 1);
        cur.splice(toIdx, 0, dragged);
        order = cur;
        renderList();
      });
      host.appendChild(row);
    }
  };

  body.innerHTML = `
    <div class="publish-list-sub">${_escapeHtml(I18n.t('publish.customize_nav_desc'))}</div>
    <div class="publish-filter-row">
      <label class="publish-list-sub"><input type="checkbox" id="pub-nav-show-hidden" checked /> ${_escapeHtml(I18n.t('publish.show_hidden'))}</label>
      <button type="button" class="publish-link-btn" id="pub-nav-reset">${_escapeHtml(I18n.t('publish.reset_nav'))}</button>
    </div>
    <div id="pub-nav-list" class="publish-section-list"></div>
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn" id="pub-nav-back">${_escapeHtml(I18n.t('publish.back'))}</button>
      <button type="button" class="publish-icon-btn mod-cta" id="pub-nav-save">${_escapeHtml(I18n.t('publish.save_changes'))}</button>
    </div>
  `;

  $('pub-nav-show-hidden')?.addEventListener('change', e => { showHidden = !!e.target.checked; renderList(); });
  $('pub-nav-reset')?.addEventListener('click', () => { order = []; hidden = new Set(); renderList(); });
  $('pub-nav-back')?.addEventListener('click', () => showPublishSection('options'));
  $('pub-nav-save')?.addEventListener('click', async () => {
    opts.navigationOrder = order;
    opts.navigationHiddenItems = Array.from(hidden);
    try {
      _pubState.config = await api.publishSaveOptions(site.id, opts);
      // Or saving the options form next would put the old navigation back.
      if (_pubState.optionsDraft && _pubState.optionsDraft.siteId === site.id) {
        Object.assign(_pubState.optionsDraft.options, {
          navigationOrder: opts.navigationOrder, navigationHiddenItems: opts.navigationHiddenItems,
        });
      }
      await showPublishSection('options');
    } catch (e) { _pubShowError(e.message || String(e)); }
  });
  renderList();
}
