/* ═══════════════════════════════════════════════════════
   JASPER UI — publish_review.js
   Review Changes tree, folder tri-state checkboxes, Add
   Linked, per-file Compare Diff viewer, and Live Restore.
   ═══════════════════════════════════════════════════════ */

'use strict';

async function _renderPublishReviewSection() {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body) return;
  if (!site || !site.outputDir) {
    await showPublishSection('sites');
    return;
  }

  _pubState.collapsed.clear();
  try {
    _pubState.scan = await api.publishScanChanges(site.id);
    _pubState.diffItems = (_pubState.scan && _pubState.scan.items) || [];
  } catch (err) {
    _pubShowError((err && err.message) || String(err));
    body.innerHTML = `<div class="publish-footer"><button type="button" class="publish-icon-btn" id="pub-back-sites">${_escapeHtml(I18n.t('publish.switch_site'))}</button></div>`;
    $('pub-back-sites')?.addEventListener('click', () => showPublishSection('sites'));
    return;
  }

  const preview = (_pubState.config && _pubState.config.preview) || { running: false };
  const previewBtnLabel = preview.running
    ? I18n.t('publish.preview_stop')
    : I18n.t('publish.preview_start');
  const previewPill = preview.running && preview.url
    ? `<button type="button" class="publish-preview-pill" id="pub-open-preview">${_escapeHtml(preview.url)}</button>`
    : `<span class="publish-list-sub">${_escapeHtml(site.outputDir)}</span>`;

  body.innerHTML = `
    <div class="publish-preview-bar">
      <div class="publish-site-summary">
        <span class="publish-site-label">${_escapeHtml(I18n.t('publish.publishing_to'))}</span>
        <div class="publish-site-name-row">
          <span class="publish-site-name">${_escapeHtml(site.name)} (${_escapeHtml(site.slug)})</span>
          ${previewPill}
        </div>
      </div>
      <div class="publish-toolbar-btns">
        <button type="button" class="publish-icon-btn" id="pub-btn-preview-toggle">${_escapeHtml(previewBtnLabel)}</button>
        <button type="button" class="publish-icon-btn" id="pub-btn-open-live">${_escapeHtml(I18n.t('publish.open_live'))}</button>
        <button type="button" class="publish-icon-btn" id="pub-btn-switch" title="${_escapeHtml(I18n.t('publish.switch_site'))}">${_escapeHtml(I18n.t('publish.sites_short'))}</button>
        <button type="button" class="publish-icon-btn" id="pub-btn-options" title="${_escapeHtml(I18n.t('publish.site_options'))}">${_escapeHtml(I18n.t('publish.options_short'))}</button>
        <button type="button" class="publish-icon-btn" id="pub-btn-filters" title="${_escapeHtml(I18n.t('publish.manage_filters'))}">${_escapeHtml(I18n.t('publish.filters_short'))}</button>
        <button type="button" class="publish-icon-btn" id="pub-btn-folder" title="${_escapeHtml(I18n.t('publish.open_output_folder'))}">${_escapeHtml(I18n.t('publish.folder_short'))}</button>
      </div>
    </div>
    <div class="publish-filter-row">
      <input type="search" class="publish-input" id="pub-filter-input" placeholder="${_escapeHtml(I18n.t('publish.filter_placeholder'))}" value="${_escapeHtml(_pubState.filterQuery)}" />
      <button type="button" class="publish-icon-btn" id="pub-btn-add-linked" title="${_escapeHtml(I18n.t('publish.add_linked_desc'))}">${_escapeHtml(I18n.t('publish.add_linked'))}</button>
    </div>
    <div id="pub-no-changes" class="publish-list-sub" ${(_pubState.diffItems.length > 0) ? 'hidden' : ''}>${_escapeHtml(I18n.t('publish.no_changes'))}</div>
    <div class="publish-sections" id="pub-sections-host"></div>
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn" id="pub-btn-cancel">${_escapeHtml(I18n.t('generic.cancel'))}</button>
      <button type="button" class="publish-icon-btn mod-cta" id="pub-btn-publish">${_escapeHtml(I18n.t('publish.button_publish'))}</button>
    </div>
  `;

  $('pub-open-preview')?.addEventListener('click', () => api.publishOpenPreview(site.id, null).catch(e => _pubShowError(e.message || String(e))));
  $('pub-btn-open-live')?.addEventListener('click', () => api.publishOpenPreview(site.id, null).catch(e => _pubShowError(e.message || String(e))));
  $('pub-btn-preview-toggle')?.addEventListener('click', async () => {
    try {
      const next = preview.running ? await api.publishStopPreview() : await api.publishStartPreview(site.id);
      _pubState.config.preview = next;
      await _renderPublishReviewSection();
    } catch (e) { _pubShowError(e.message || String(e)); }
  });
  $('pub-btn-switch')?.addEventListener('click', () => showPublishSection('sites'));
  $('pub-btn-options')?.addEventListener('click', () => showPublishSection('options'));
  $('pub-btn-filters')?.addEventListener('click', () => showPublishSection('filters'));
  $('pub-btn-folder')?.addEventListener('click', () => api.publishOpenOutputFolder(site.id).catch(e => _pubShowError(e.message || String(e))));
  $('pub-btn-cancel')?.addEventListener('click', closePublishModal);

  const filterInput = $('pub-filter-input');
  filterInput?.addEventListener('input', () => {
    _pubState.filterQuery = filterInput.value;
    _renderAllDiffSections();
  });

  $('pub-btn-add-linked')?.addEventListener('click', async () => {
    const selected = _pubState.diffItems.filter(i => i.checked && i.status !== 'deleted').map(i => i.path);
    try {
      const linked = await api.publishFindLinked(site.id, selected);
      let added = 0;
      const set = new Set(linked || []);
      for (const item of _pubState.diffItems) {
        if (set.has(item.path) && item.status === 'new' && !item.checked) {
          item.checked = true;
          added += 1;
        }
      }
      _renderAllDiffSections();
      showToast(I18n.t('publish.added_linked', { count: added }));
    } catch (e) { _pubShowError(e.message || String(e)); }
  });

  $('pub-btn-publish')?.addEventListener('click', async () => {
    const actions = [];
    for (const item of _pubState.diffItems) {
      if (!item.checked) continue;
      const action = (item.status === 'deleted' || item.status === 'to-delete') ? 'delete' : 'publish';
      actions.push({ path: item.path, action });
    }
    if (actions.length === 0) {
      showToast(I18n.t('publish.select_at_least_one'));
      return;
    }
    await showPublishSection('progress', actions);
  });

  _renderAllDiffSections();
}

function _renderAllDiffSections() {
  const host = $('pub-sections-host');
  if (!host) return;
  const changed = _pubState.diffItems.filter(i => i.status === 'changed' || i.status === 'deleted');
  const unchanged = _pubState.diffItems.filter(i => i.status === 'to-delete');
  const fresh = _pubState.diffItems.filter(i => i.status === 'new');
  const hasChanged = changed.length > 0;

  host.innerHTML = '';
  host.appendChild(_buildDiffSectionCard('changed', I18n.t('publish.section_changed'), changed, !hasChanged));
  host.appendChild(_buildDiffSectionCard('to-delete', I18n.t('publish.section_unchanged'), unchanged, true));
  host.appendChild(_buildDiffSectionCard('new', I18n.t('publish.section_new'), fresh, hasChanged));
}

// Every tick rebuilds the lists, so what the user opened or closed is kept
// outside the DOM. `id` is a section key, or section key + '/' + folder path.
function _pubCollapsed(id, byDefault) {
  return _pubState.collapsed.has(id) ? _pubState.collapsed.get(id) : byDefault;
}

function _pubToggleCollapsed(id, el) {
  _pubState.collapsed.set(id, el.classList.toggle('is-collapsed'));
}

function _buildDiffSectionCard(key, title, items, startCollapsed) {
  const card = document.createElement('div');
  card.className = 'publish-section-card' + (_pubCollapsed(key, startCollapsed) ? ' is-collapsed' : '');
  card.dataset.section = key;

  const q = (_pubState.filterQuery || '').trim().toLowerCase();
  const visibleItems = q ? items.filter(i => i.checked || i.path.toLowerCase().includes(q)) : items;
  const selCount = items.filter(i => i.checked).length;

  const hdr = document.createElement('div');
  hdr.className = 'publish-section-hdr';
  hdr.innerHTML = `
    <button type="button" class="publish-section-toggle">
      <span class="publish-caret">&#9662;</span>
      <span>${_escapeHtml(title)}</span>
    </button>
    <span class="publish-count-pill${selCount > 0 ? ' has-sel' : ''}">${selCount}/${items.length}</span>
    <button type="button" class="publish-link-btn" data-act="all">${_escapeHtml(I18n.t('publish.select_all'))}</button>
    <button type="button" class="publish-link-btn" data-act="none">${_escapeHtml(I18n.t('publish.deselect_all'))}</button>
  `;
  hdr.querySelector('.publish-section-toggle').addEventListener('click', () => _pubToggleCollapsed(key, card));
  hdr.querySelector('[data-act="all"]').addEventListener('click', () => {
    items.forEach(i => { i.checked = true; });
    _renderAllDiffSections();
  });
  hdr.querySelector('[data-act="none"]').addEventListener('click', () => {
    items.forEach(i => { i.checked = false; });
    _renderAllDiffSections();
  });

  const list = document.createElement('div');
  list.className = 'publish-section-list';
  const tree = _buildFolderTree(visibleItems);
  _appendTreeNodes(list, tree, items, key);
  card.appendChild(hdr);
  card.appendChild(list);
  return card;
}

function _buildFolderTree(items) {
  const root = { folders: new Map(), files: [] };
  for (const item of items) {
    const parts = item.path.split('/');
    let cur = root;
    for (let i = 0; i < parts.length - 1; i++) {
      const name = parts[i];
      if (!cur.folders.has(name)) cur.folders.set(name, { folders: new Map(), files: [] });
      cur = cur.folders.get(name);
    }
    cur.files.push(item);
  }
  return root;
}

function _collectFolderFiles(node, out) {
  node.files.forEach(f => out.push(f));
  for (const sub of node.folders.values()) _collectFolderFiles(sub, out);
}

function _appendTreeNodes(parentEl, node, sectionItems, parentId) {
  const folderNames = Array.from(node.folders.keys()).sort((a, b) => a.localeCompare(b));
  for (const name of folderNames) {
    const sub = node.folders.get(name);
    const folderId = `${parentId}/${name}`;
    const subFiles = [];
    _collectFolderFiles(sub, subFiles);
    const checkedCount = subFiles.filter(f => f.checked).length;

    const row = document.createElement('div');
    row.className = 'publish-tree-folder';
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = subFiles.length > 0 && checkedCount === subFiles.length;
    cb.indeterminate = checkedCount > 0 && checkedCount < subFiles.length;
    cb.addEventListener('change', () => {
      subFiles.forEach(f => { f.checked = cb.checked; });
      _renderAllDiffSections();
    });

    const kids = document.createElement('div');
    kids.className = 'publish-tree-children' + (_pubCollapsed(folderId, false) ? ' is-collapsed' : '');
    const caret = document.createElement('span');
    caret.className = 'publish-caret';
    caret.innerHTML = '&#9662;';
    const label = document.createElement('span');
    label.className = 'publish-tree-name';
    label.textContent = name;
    label.style.cursor = 'pointer';
    label.addEventListener('click', () => _pubToggleCollapsed(folderId, kids));

    row.appendChild(cb);
    row.appendChild(caret);
    row.appendChild(label);
    parentEl.appendChild(row);
    _appendTreeNodes(kids, sub, sectionItems, folderId);
    parentEl.appendChild(kids);
  }

  const files = node.files.slice().sort((a, b) => a.path.localeCompare(b.path));
  for (const item of files) {
    const row = document.createElement('div');
    row.className = 'publish-tree-file';
    row.dataset.path = item.path;
    const cb = document.createElement('input');
    cb.type = 'checkbox';
    cb.checked = !!item.checked;
    cb.addEventListener('change', () => {
      item.checked = cb.checked;
      _renderAllDiffSections();
    });

    const nameEl = document.createElement('span');
    nameEl.className = 'publish-tree-name';
    nameEl.textContent = item.path.split('/').pop();
    nameEl.title = item.path;

    const flair = document.createElement('span');
    flair.className = 'publish-flair is-' + item.status;
    flair.textContent = item.status === 'to-delete' ? I18n.t('publish.status_published') : item.status;

    row.appendChild(cb);
    row.appendChild(nameEl);
    row.appendChild(flair);

    if (item.status === 'changed') {
      const cmpBtn = document.createElement('button');
      cmpBtn.type = 'button';
      cmpBtn.className = 'publish-link-btn';
      cmpBtn.textContent = I18n.t('publish.compare_short');
      cmpBtn.addEventListener('click', e => {
        e.stopPropagation();
        showPublishSection('compare', item.path);
      });
      row.appendChild(cmpBtn);
    }

    row.addEventListener('contextmenu', e => {
      e.preventDefault();
      e.stopPropagation();
      const menu = [];
      if (item.status === 'changed') {
        menu.push({ label: I18n.t('publish.compare_with_live'), action: () => showPublishSection('compare', item.path) });
      }
      if (item.status === 'changed' || item.status === 'deleted') {
        menu.push({ label: I18n.t('publish.use_live_version'), action: () => _confirmRestorePublished(item.path) });
      }
      if (item.status !== 'deleted') {
        menu.push({ label: I18n.t('publish.open_file'), action: () => {
          closePublishModal();
          if (typeof openFileInEditor === 'function') openFileInEditor(displayName(item.path), item.path);
        } });
      }
      if (item.status !== 'new') {
        menu.push({ label: I18n.t('publish.open_live'), action: () => openCurrentFileInPublishedSite(item.path) });
      }
      if (menu.length && typeof showContextMenu === 'function') {
        showContextMenu(e.clientX, e.clientY, menu);
      }
    });
    parentEl.appendChild(row);
  }
}

async function _renderPublishCompareSection(path) {
  const body = $('publish-modal-body');
  const site = _pubActiveSite();
  if (!body || !site) return;
  let cmp;
  try {
    cmp = await api.publishCompareFile(site.id, path);
  } catch (err) {
    _pubShowError((err && err.message) || String(err));
    body.innerHTML = `<div class="publish-footer"><button type="button" class="publish-icon-btn" id="pub-cmp-back">${_escapeHtml(I18n.t('publish.back'))}</button></div>`;
    $('pub-cmp-back')?.addEventListener('click', () => showPublishSection('review'));
    return;
  }

  let contentHtml = '';
  if (cmp.kind === 'text') {
    const lines = (cmp.lines || []).map(l => {
      const prefix = l.kind === 'add' ? '+ ' : l.kind === 'del' ? '- ' : '  ';
      const cls = l.kind === 'add' ? ' is-add' : l.kind === 'del' ? ' is-del' : '';
      return `<div class="publish-diff-line${cls}">${_escapeHtml(prefix + l.text)}</div>`;
    }).join('');
    contentHtml = `<div class="publish-diff-viewer">${lines || '<div class="publish-diff-line">(empty)</div>'}</div>`;
  } else if (cmp.kind === 'image') {
    contentHtml = `
      <div class="publish-img-compare">
        <div class="publish-img-pane">
          <div class="publish-list-sub">${_escapeHtml(I18n.t('publish.live_version'))} (${cmp.liveSize} B)</div>
          ${cmp.liveDataUrl ? `<img src="${_escapeHtml(cmp.liveDataUrl)}" alt="live" />` : ''}
        </div>
        <div class="publish-img-pane">
          <div class="publish-list-sub">${_escapeHtml(I18n.t('publish.local_version'))} (${cmp.localSize} B)</div>
          ${cmp.localDataUrl ? `<img src="${_escapeHtml(cmp.localDataUrl)}" alt="local" />` : ''}
        </div>
      </div>`;
  } else {
    contentHtml = `<div class="publish-list-sub">Binary file: local ${cmp.localSize} B vs published ${cmp.liveSize} B</div>`;
  }

  body.innerHTML = `
    <div class="publish-list-sub">${_escapeHtml(path)}</div>
    ${contentHtml}
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn mod-danger" id="pub-cmp-restore">${_escapeHtml(I18n.t('publish.use_live_version'))}</button>
      <button type="button" class="publish-icon-btn mod-cta" id="pub-cmp-back">${_escapeHtml(I18n.t('publish.back'))}</button>
    </div>
  `;
  $('pub-cmp-back')?.addEventListener('click', () => showPublishSection('review'));
  $('pub-cmp-restore')?.addEventListener('click', () => _confirmRestorePublished(path));
}

async function _confirmRestorePublished(path) {
  const site = _pubActiveSite();
  if (!site) return;
  const body = $('publish-modal-body');
  if (!body) return;
  _pubSetTitle(I18n.t('publish.confirm_override_title'));
  body.innerHTML = `
    <p>${_escapeHtml(I18n.t('publish.confirm_override_desc', { path }))}</p>
    <div class="publish-footer">
      <button type="button" class="publish-icon-btn" id="pub-rst-cancel">${_escapeHtml(I18n.t('generic.cancel'))}</button>
      <button type="button" class="publish-icon-btn mod-danger" id="pub-rst-ok">${_escapeHtml(I18n.t('publish.proceed'))}</button>
    </div>
  `;
  $('pub-rst-cancel')?.addEventListener('click', () => showPublishSection('review'));
  $('pub-rst-ok')?.addEventListener('click', async () => {
    try {
      await api.publishRestoreFile(site.id, path);
      if (typeof reloadVaultTree === 'function') await reloadVaultTree();
      showToast(I18n.t('publish.restored_toast'));
      await showPublishSection('review');
    } catch (e) { _pubShowError(e.message || String(e)); }
  });
}
