/* ═══════════════════════════════════════════════════════
   JASPER UI — export_panel.js
   Export tab view inside the Import & Export modal.
   ═══════════════════════════════════════════════════════ */

'use strict';

function _findExportFormat(id) {
  return (_transferState.exportFormats || []).find(f => f.id === id) || null;
}

function _vaultFolderList() {
  const seen = new Set();
  const out = [];
  for (const node of (typeof VAULT !== 'undefined' && Array.isArray(VAULT) ? VAULT : [])) {
    if (node && node.type === 'folder' && node.rel_path && !seen.has(node.rel_path)) {
      seen.add(node.rel_path);
      out.push(node.rel_path);
    }
  }
  return out.sort();
}

function _activeExportNotePath() {
  const tab = typeof _activeTab === 'function' ? _activeTab() : null;
  if (!tab || tab.type !== 'md' || !tab.path) return '';
  return tab.path;
}

function _defaultExportName(scopeKind, scopePath) {
  if (scopeKind === 'single-note' && scopePath) {
    const leaf = scopePath.split('/').pop() || 'note';
    return leaf.replace(/\.md$/i, '');
  }
  if (scopeKind === 'folder' && scopePath) {
    return scopePath.split('/').pop() || 'folder-export';
  }
  const labelEl = $('vault-name-label');
  const vname = labelEl && labelEl.textContent ? labelEl.textContent.trim() : '';
  return vname || 'jasper-vault-export';
}

async function _renderExportTab(body) {
  const stateExp = _transferState.exp;
  if (!_transferState.exportFormats.length) {
    _transferState.exportFormats = (await api.transferListExportFormats()) || [];
  }
  if (!stateExp.formatId && _transferState.exportFormats.length) {
    stateExp.formatId = _transferState.exportFormats[0].id;
  }
  const fmt = _findExportFormat(stateExp.formatId) || _transferState.exportFormats[0];
  if (!fmt) {
    body.innerHTML = `<div class="transfer-source-summary">${_escapeHtml(I18n.t('transfer.no_formats'))}</div>`;
    return;
  }
  stateExp.formatId = fmt.id;

  const activeNote = stateExp.scopeNotePath || _activeExportNotePath();
  if (stateExp.scopeKind === 'single-note' && !activeNote) {
    stateExp.scopeKind = 'vault';
  }
  const folders = _vaultFolderList();
  if (stateExp.scopeKind === 'folder' && !stateExp.scopeFolder && folders.length) {
    stateExp.scopeFolder = folders[0];
  }

  const pickedDest = stateExp.pickedDest;
  const destLabel = fmt.destinationKind === 'folder'
    ? I18n.t('transfer.pick_export_folder')
    : I18n.t('transfer.pick_export_file');
  const destText = pickedDest
    ? `${pickedDest.name} (${pickedDest.path})`
    : I18n.t('transfer.no_dest_picked');

  body.innerHTML = `
    <div class="transfer-section">
      <div class="transfer-section-title">${_escapeHtml(I18n.t('transfer.scope_section'))}</div>
      <div class="transfer-row">
        <div class="transfer-row-label">
          <strong>${_escapeHtml(I18n.t('transfer.export_scope'))}</strong>
          <span>${activeNote ? _escapeHtml(activeNote) : _escapeHtml(I18n.t('transfer.scope_vault_hint'))}</span>
        </div>
        <div class="transfer-row-control">
          <select class="transfer-select" id="exp-scope-kind">
            <option value="single-note"${stateExp.scopeKind === 'single-note' ? ' selected' : ''}${activeNote ? '' : ' disabled'}>${_escapeHtml(I18n.t('transfer.scope_current_note'))}</option>
            <option value="folder"${stateExp.scopeKind === 'folder' ? ' selected' : ''}${folders.length ? '' : ' disabled'}>${_escapeHtml(I18n.t('transfer.scope_folder'))}</option>
            <option value="vault"${stateExp.scopeKind === 'vault' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.scope_vault'))}</option>
          </select>
        </div>
      </div>
      ${stateExp.scopeKind === 'folder' ? `
        <div class="transfer-row">
          <div class="transfer-row-label">
            <strong>${_escapeHtml(I18n.t('transfer.select_folder'))}</strong>
          </div>
          <div class="transfer-row-control">
            <select class="transfer-select" id="exp-scope-folder">
              ${folders.map(f => `<option value="${_escapeHtml(f)}"${stateExp.scopeFolder === f ? ' selected' : ''}>${_escapeHtml(f)}</option>`).join('')}
            </select>
          </div>
        </div>` : ''}
    </div>

    <div class="transfer-section">
      <div class="transfer-section-title">${_escapeHtml(I18n.t('transfer.format_section'))}</div>
      <div class="transfer-row">
        <div class="transfer-row-label">
          <strong>${_escapeHtml(I18n.t('transfer.export_format'))}</strong>
          <span>${_escapeHtml(fmt.description || '')}</span>
        </div>
        <div class="transfer-row-control">
          <select class="transfer-select" id="exp-format-select">
            ${_transferState.exportFormats.map(f => `<option value="${_escapeHtml(f.id)}"${f.id === fmt.id ? ' selected' : ''}>${_escapeHtml(f.label)}</option>`).join('')}
          </select>
          ${stateExp.scopeKind === 'single-note' && activeNote
            ? `<button type="button" class="settings-btn" id="exp-quick-pdf-btn">${_escapeHtml(I18n.t('commands.export-pdf'))}</button>`
            : ''}
        </div>
      </div>
      <div class="transfer-row">
        <div class="transfer-row-label">
          <strong>${_escapeHtml(I18n.t('transfer.destination_section'))}</strong>
          <span class="transfer-source-summary" id="exp-dest-summary">${_escapeHtml(destText)}</span>
        </div>
        <div class="transfer-row-control">
          <button type="button" class="settings-btn" id="exp-pick-dest-btn">${_escapeHtml(destLabel)}</button>
        </div>
      </div>
    </div>

    <div class="transfer-section">
      <div class="transfer-section-title">${_escapeHtml(I18n.t('transfer.format_options'))}</div>
      <div class="transfer-row">
        <div class="transfer-row-label">
          <strong>${_escapeHtml(I18n.t('transfer.wikilinks'))}</strong>
        </div>
        <div class="transfer-row-control">
          <select class="transfer-select" id="exp-wikilink-mode">
            <option value="standard-markdown"${stateExp.wikilinkMode === 'standard-markdown' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.wikilinks_standard'))}</option>
            <option value="keep-wikilinks"${stateExp.wikilinkMode === 'keep-wikilinks' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.wikilinks_keep'))}</option>
            <option value="plain-text"${stateExp.wikilinkMode === 'plain-text' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.wikilinks_plain'))}</option>
          </select>
        </div>
      </div>
      <div class="transfer-row">
        <div class="transfer-row-label">
          <strong>${_escapeHtml(I18n.t('transfer.frontmatter'))}</strong>
        </div>
        <div class="transfer-row-control">
          <select class="transfer-select" id="exp-frontmatter-mode">
            <option value="keep"${stateExp.frontmatterMode === 'keep' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.frontmatter_keep'))}</option>
            <option value="strip"${stateExp.frontmatterMode === 'strip' ? ' selected' : ''}>${_escapeHtml(I18n.t('transfer.frontmatter_strip'))}</option>
          </select>
        </div>
      </div>
      <div class="transfer-checks">
        <label class="transfer-check">
          <input type="checkbox" id="exp-include-attachments"${stateExp.includeAttachments ? ' checked' : ''} />
          <span>${_escapeHtml(I18n.t('transfer.include_attachments'))}</span>
        </label>
        <label class="transfer-check">
          <input type="checkbox" id="exp-flatten-folders"${stateExp.flattenFolders ? ' checked' : ''} />
          <span>${_escapeHtml(I18n.t('transfer.flatten_folders'))}</span>
        </label>
        <label class="transfer-check">
          <input type="checkbox" id="exp-title-h1"${stateExp.titleAsH1 ? ' checked' : ''} />
          <span>${_escapeHtml(I18n.t('transfer.title_as_h1'))}</span>
        </label>
      </div>
    </div>

    ${_renderTransferProgressSection('export')}

    <div class="transfer-footer">
      <div class="transfer-actions">
        ${_transferState.progress.lastOutputPath
          ? `<button type="button" class="settings-btn" id="exp-reveal-btn">${_escapeHtml(I18n.t('transfer.reveal_output'))}</button>`
          : ''}
      </div>
      <div class="transfer-actions">
        ${_transferState.running
          ? `<button type="button" class="settings-btn danger" id="exp-cancel-btn">${_escapeHtml(I18n.t('generic.cancel'))}</button>`
          : `<button type="button" class="settings-btn primary" id="exp-run-btn">${_escapeHtml(I18n.t('transfer.start_export'))}</button>`}
      </div>
    </div>`;

  _bindExportEvents(fmt, activeNote);
}

function _bindExportEvents(fmt, activeNote) {
  const stateExp = _transferState.exp;

  $('exp-scope-kind')?.addEventListener('change', e => {
    stateExp.scopeKind = e.target.value;
    if (stateExp.scopeKind === 'single-note' && !stateExp.scopeNotePath) {
      stateExp.scopeNotePath = activeNote;
    }
    _renderActiveTransferTab();
  });

  $('exp-scope-folder')?.addEventListener('change', e => {
    stateExp.scopeFolder = e.target.value;
  });

  $('exp-format-select')?.addEventListener('change', e => {
    stateExp.formatId = e.target.value;
    stateExp.pickedDest = null;
    _renderActiveTransferTab();
  });

  $('exp-quick-pdf-btn')?.addEventListener('click', () => {
    const target = stateExp.scopeNotePath || activeNote;
    closeImportExportModal();
    if (typeof exportNoteToPdf === 'function') exportNoteToPdf(target);
  });

  $('exp-pick-dest-btn')?.addEventListener('click', async () => {
    _transferShowError('');
    const scopePath = stateExp.scopeKind === 'single-note'
      ? (stateExp.scopeNotePath || activeNote)
      : stateExp.scopeFolder;
    const defName = _defaultExportName(stateExp.scopeKind, scopePath);
    try {
      const dest = await api.transferPickExportDestination(fmt.id, defName);
      if (dest) {
        stateExp.pickedDest = dest;
        _renderActiveTransferTab();
      }
    } catch (err) {
      _transferShowError((err && err.message) || String(err));
    }
  });

  $('exp-wikilink-mode')?.addEventListener('change', e => {
    stateExp.wikilinkMode = e.target.value;
  });
  $('exp-frontmatter-mode')?.addEventListener('change', e => {
    stateExp.frontmatterMode = e.target.value;
  });
  $('exp-include-attachments')?.addEventListener('change', e => {
    stateExp.includeAttachments = !!e.target.checked;
  });
  $('exp-flatten-folders')?.addEventListener('change', e => {
    stateExp.flattenFolders = !!e.target.checked;
  });
  $('exp-title-h1')?.addEventListener('change', e => {
    stateExp.titleAsH1 = !!e.target.checked;
  });

  $('exp-reveal-btn')?.addEventListener('click', () => {
    api.transferRevealOutput().catch(err => {
      _transferShowError((err && err.message) || String(err));
    });
  });

  $('exp-cancel-btn')?.addEventListener('click', () => {
    api.transferCancelExport().catch(() => {});
  });

  $('exp-run-btn')?.addEventListener('click', () => _runExportFlow(fmt, activeNote));
}

async function _runExportFlow(fmt, activeNote) {
  const stateExp = _transferState.exp;
  _transferShowError('');
  if (!stateExp.pickedDest) {
    _transferShowError(I18n.t('transfer.err_no_dest'));
    return;
  }

  let scope;
  if (stateExp.scopeKind === 'single-note') {
    const target = stateExp.scopeNotePath || activeNote;
    if (!target) {
      _transferShowError(I18n.t('pdf.no_active_note'));
      return;
    }
    scope = { kind: 'single-note', value: target };
  } else if (stateExp.scopeKind === 'folder') {
    scope = { kind: 'folder', value: stateExp.scopeFolder || '' };
  } else {
    scope = { kind: 'vault' };
  }

  _transferResetProgress(I18n.t('transfer.running_export'));
  _transferState.running = true;
  _renderActiveTransferTab();

  try {
    const res = await api.transferRunExport({
      formatId: fmt.id,
      options: {
        scope,
        wikilinkMode: stateExp.wikilinkMode,
        frontmatterMode: stateExp.frontmatterMode,
        includeAttachments: stateExp.includeAttachments,
        flattenFolders: stateExp.flattenFolders,
        titleAsH1: stateExp.titleAsH1,
      },
    });
    _transferApplyFinalResult(res);
    if (res && res.ok) {
      showToast(I18n.t('transfer.export_done', { notes: String(res.stats.notes || 0) }));
    } else if (res && res.error) {
      _transferShowError(res.error);
    }
  } catch (err) {
    _transferShowError((err && err.message) || String(err));
  } finally {
    _transferState.running = false;
    _renderActiveTransferTab();
  }
}
