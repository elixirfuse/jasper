/* ═══════════════════════════════════════════════════════
   JASPER UI — export_modal.js
   Export modal shell, progress/log state, and vault-switch
   cleanup. Delegates Import requests to modals_import.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

const _transferState = {
  open: false,
  tab: 'export',
  running: false,
  unlisten: null,
  exportFormats: [],
  exp: {
    formatId: 'markdown-folder',
    scopeKind: 'vault',
    scopeNotePath: '',
    scopeFolder: '',
    pickedDest: null,
    wikilinkMode: 'standard-markdown',
    frontmatterMode: 'keep',
    includeAttachments: true,
    flattenFolders: false,
    titleAsH1: false,
  },
  progress: {
    direction: '',
    active: false,
    status: '',
    current: 0,
    total: 0,
    stats: null,
    log: [],
    lastOutputPath: '',
  },
};

function _ensureTransferModalDom() {
  let overlay = $('transfer-modal-overlay');
  if (overlay) return overlay;
  overlay = document.createElement('div');
  overlay.id = 'transfer-modal-overlay';
  overlay.className = 'transfer-overlay hidden';
  overlay.setAttribute('role', 'dialog');
  overlay.setAttribute('aria-modal', 'true');
  overlay.setAttribute('aria-labelledby', 'transfer-modal-title');
  overlay.innerHTML = `
    <div class="transfer-modal" id="transfer-modal-dialog">
      <div class="transfer-modal-header">
        <div class="transfer-modal-title-group">
          <div class="transfer-modal-title" id="transfer-modal-title" data-i18n-text="transfer.export_title">${_escapeHtml(I18n.t('transfer.export_title'))}</div>
          <div class="transfer-tabs" role="tablist">
            <button type="button" class="transfer-tab" role="tab" id="transfer-tab-import" data-transfer-tab="import" data-i18n-text="transfer.tab_import" aria-selected="false">${_escapeHtml(I18n.t('transfer.tab_import'))}</button>
            <button type="button" class="transfer-tab active" role="tab" id="transfer-tab-export" data-transfer-tab="export" data-i18n-text="transfer.tab_export" aria-selected="true">${_escapeHtml(I18n.t('transfer.tab_export'))}</button>
          </div>
        </div>
        <button type="button" class="transfer-close-btn" id="transfer-modal-close" title="${_escapeHtml(I18n.t('generic.close'))}" aria-label="${_escapeHtml(I18n.t('generic.close'))}" data-i18n-title="generic.close" data-i18n-aria-label="generic.close">&times;</button>
      </div>
      <div class="transfer-error-banner hidden" id="transfer-error-banner"></div>
      <div class="transfer-modal-body" id="transfer-modal-body"></div>
    </div>`;
  document.body.appendChild(overlay);

  $('transfer-modal-close').addEventListener('click', closeImportExportModal);
  overlay.addEventListener('click', e => {
    if (e.target === overlay && !_transferState.running) closeImportExportModal();
  });
  $('transfer-tab-import')?.addEventListener('click', () => {
    if (_transferState.running) return;
    closeImportExportModal();
    if (typeof openImportModal === 'function') openImportModal();
  });
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && _transferState.open && !_transferState.running) {
      closeImportExportModal();
    }
  });
  return overlay;
}

function _syncTransferTabButtons() {
  const impBtn = $('transfer-tab-import');
  const expBtn = $('transfer-tab-export');
  if (impBtn) {
    impBtn.classList.remove('active');
    impBtn.setAttribute('aria-selected', 'false');
    impBtn.disabled = _transferState.running;
  }
  if (expBtn) {
    expBtn.classList.add('active');
    expBtn.setAttribute('aria-selected', 'true');
    expBtn.disabled = _transferState.running;
  }
}

function _transferShowError(msg) {
  const el = $('transfer-error-banner');
  if (!el) return;
  if (!msg) {
    el.textContent = '';
    el.classList.add('hidden');
    return;
  }
  el.textContent = msg;
  el.classList.remove('hidden');
}

function _transferResetProgress(initialStatus) {
  _transferState.progress = {
    direction: 'export',
    active: true,
    status: initialStatus || '',
    current: 0,
    total: 0,
    stats: null,
    log: [],
    lastOutputPath: '',
  };
}

function _transferApplyFinalResult(res) {
  if (!res) return;
  _transferState.progress.stats = res.stats || null;
  _transferState.progress.log = Array.isArray(res.log) ? res.log : [];
  _transferState.progress.lastOutputPath = res.outputPath || '';
  if (res.stats && res.stats.progressTotal > 0) {
    _transferState.progress.current = res.stats.progressCurrent;
    _transferState.progress.total = res.stats.progressTotal;
  } else if (res.ok) {
    _transferState.progress.current = 1;
    _transferState.progress.total = 1;
  }
  _transferState.progress.status = res.stats && res.stats.cancelled
    ? I18n.t('transfer.status_cancelled')
    : (res.ok ? I18n.t('transfer.status_done') : I18n.t('transfer.status_failed'));
}

// Every failed or skipped file, then the newest other entries while the list is
// under `max` rows, in log order. A plain tail hid a failure early in the run.
function _transferVisibleLog(log, max = 120) {
  const isProblem = item => item.outcome === 'failed' || item.outcome === 'skipped';
  const others = log.filter(item => !isProblem(item));
  let hide = others.length - Math.max(0, max - (log.length - others.length));
  return log.filter(item => isProblem(item) || --hide < 0);
}

function _renderTransferProgressSection(direction) {
  const p = _transferState.progress;
  if (!p.active || p.direction !== direction) return '';
  const pct = p.total > 0 ? Math.min(100, Math.round((p.current / p.total) * 100)) : 0;
  const statsHtml = p.stats ? `
    <div class="transfer-stats">
      <span>${_escapeHtml(I18n.t('transfer.stat_notes', { count: String(p.stats.notes || 0) }))}</span>
      <span>${_escapeHtml(I18n.t('transfer.stat_attachments', { count: String(p.stats.attachments || 0) }))}</span>
      <span>${_escapeHtml(I18n.t('transfer.stat_skipped', { count: String(p.stats.skipped || 0) }))}</span>
      <span>${_escapeHtml(I18n.t('transfer.stat_failed', { count: String(p.stats.failed || 0) }))}</span>
    </div>` : '';

  const logHtml = p.log.length ? `
    <div class="transfer-log" id="transfer-log-list">
      ${_transferVisibleLog(p.log).map(item => {
        const cls = item.outcome === 'failed' ? 'is-failed'
          : (item.outcome === 'skipped' ? 'is-skipped' : 'is-message');
        const reason = item.reason ? ` — ${item.reason}` : '';
        return `<div class="transfer-log-row">
          <span class="transfer-log-badge ${cls}">${_escapeHtml(item.outcome || 'message')}</span>
          <span>${_escapeHtml(item.name || '')}${_escapeHtml(reason)}</span>
        </div>`;
      }).join('')}
    </div>` : '';

  return `
    <div class="transfer-progress-box" id="transfer-progress-box">
      <div class="transfer-row">
        <strong id="transfer-progress-status">${_escapeHtml(p.status)}</strong>
        <span id="transfer-progress-pct">${pct}%</span>
      </div>
      <div class="transfer-progress-bar"><div class="transfer-progress-fill" id="transfer-progress-fill" style="--progress:${pct / 100}"></div></div>
      ${statsHtml}
      ${logHtml}
    </div>`;
}

function _handleTransferProgressEvent(payload) {
  if (!payload || !_transferState.open) return;
  if (payload.direction && payload.direction !== 'export') return;
  const p = _transferState.progress;
  p.active = true;
  if (payload.kind === 'status' && typeof payload.status === 'string') {
    p.status = payload.status;
    const el = $('transfer-progress-status');
    if (el) el.textContent = p.status;
  } else if (payload.kind === 'progress') {
    p.current = Number(payload.current) || 0;
    p.total = Number(payload.total) || 0;
    const pct = p.total > 0 ? Math.min(100, Math.round((p.current / p.total) * 100)) : 0;
    const fill = $('transfer-progress-fill');
    const pctEl = $('transfer-progress-pct');
    if (fill) fill.style.setProperty('--progress', String(pct / 100));
    if (pctEl) pctEl.textContent = `${pct}%`;
  } else if (payload.kind === 'log' && payload.entry) {
    p.log.push(payload.entry);
  }
}

async function _renderActiveTransferTab() {
  const body = $('transfer-modal-body');
  if (!body) return;
  _syncTransferTabButtons();
  try {
    await _renderExportTab(body);
  } catch (err) {
    _transferShowError((err && err.message) || String(err));
  }
}

async function openImportExportModal(opts) {
  opts = opts || {};
  if (opts.tab === 'import') {
    if (typeof openImportModal === 'function') return openImportModal();
    return;
  }
  if (!state.activeVaultId && (typeof VAULT === 'undefined' || VAULT.length === 0)) {
    showToast(I18n.t('transfer.no_vault'));
    return;
  }
  const overlay = _ensureTransferModalDom();
  if (typeof translateDOMTree === 'function') translateDOMTree(overlay);
  const closeBtn = $('transfer-modal-close');
  if (closeBtn) closeBtn.setAttribute('aria-label', I18n.t('generic.close'));
  _transferState.open = true;
  _transferState.tab = 'export';

  if (opts.scope) {
    _transferState.exp.scopeKind = opts.scope;
    _transferState.exp.scopeNotePath = opts.scope === 'single-note' ? (opts.scopePath || '') : '';
    if (opts.scope === 'folder') _transferState.exp.scopeFolder = opts.scopePath || '';
  } else {
    _transferState.exp.scopeKind = 'vault';
    _transferState.exp.scopeNotePath = '';
  }

  _transferShowError('');
  overlay.classList.remove('hidden');

  if (!_transferState.unlisten && typeof api.listenTransferProgress === 'function') {
    try {
      _transferState.unlisten = await api.listenTransferProgress(_handleTransferProgressEvent);
    } catch (_) {}
  }

  await _renderActiveTransferTab();
}

function openExportModal(opts) {
  return openImportExportModal(Object.assign({}, opts || {}, { tab: 'export' }));
}

function closeImportExportModal() {
  if (_transferState.running) return;
  const overlay = $('transfer-modal-overlay');
  if (overlay) overlay.classList.add('hidden');
  _transferState.open = false;
  _transferShowError('');
  if (typeof _transferState.unlisten === 'function') {
    try { _transferState.unlisten(); } catch (_) {}
    _transferState.unlisten = null;
  }
}

function closeExportModal() {
  return closeImportExportModal();
}

function resetExportState() {
  _transferState.running = false;
  closeImportExportModal();
  Object.assign(_transferState.exp, {
    scopeKind: 'vault',
    scopeNotePath: '',
    scopeFolder: '',
    pickedDest: null,
  });
  _transferState.progress = {
    direction: '',
    active: false,
    status: '',
    current: 0,
    total: 0,
    stats: null,
    log: [],
    lastOutputPath: '',
  };
}
