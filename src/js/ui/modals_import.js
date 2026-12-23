/* ═══════════════════════════════════════════════════════
   JASPER UI — modals_import.js
   "Import notes" modal: pick a third-party export, run the
   jasper-import engine through the backend, show the result.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Security: the source path never reaches JS. api.importPickSource opens the
// native picker in Rust and returns only a display name; import_run consumes
// the parked path. Every export-derived string (picked name, log names and
// reasons, progress status, error) is untrusted and goes through _escapeHtml.
//
// Markup is built here on first open rather than living in index.html, so the
// modal and its headless fixture cannot drift apart.

const _imp = {
  formats: [],
  picked: null,          // { name, detectedFormat, kind } from importPickSource
  running: false,
  runId: 0,              // bumped on close so a late importRun result is dropped
  unlisten: [],          // Promise<unlisten fn>[] for the two import events
  outputTouched: false,  // user edited the folder: stop overwriting it
  liveLog: [],
  keyHandler: null,
};

function _importEl(role) {
  return document.querySelector(`#import-modal [data-role="${role}"]`);
}

function _ensureImportModal() {
  let el = $('import-modal');
  if (el) return el;
  el = document.createElement('div');
  el.className = 'modal-overlay hidden';
  el.id = 'import-modal';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.setAttribute('aria-labelledby', 'import-modal-title');
  el.innerHTML = `
  <div class="modal vault-manager import-modal">
    <button class="modal-close" data-role="close" title="Close" aria-label="Close" data-i18n-title="generic.close" data-i18n-aria-label="generic.close">×</button>
    <h2 id="import-modal-title" data-i18n-text="import.title">Import notes</h2>
    <div class="vault-create-form" data-role="form">
      <label class="vault-field-label" for="import-format" data-i18n-text="import.format_label">Format</label>
      <select class="settings-select" id="import-format" data-role="format"></select>
      <div data-role="source-section">
        <label class="vault-field-label" data-i18n-text="import.source_label">Source</label>
        <div class="vault-field-row">
          <button class="settings-btn" data-role="pick-file" data-i18n-text="import.choose_file">Choose file</button>
          <button class="settings-btn" data-role="pick-folder" data-i18n-text="import.choose_folder">Choose folder</button>
        </div>
        <div class="vault-field-label" data-role="picked"></div>
      </div>
      ${_importOptionsMarkup()}
      <label class="vault-field-label" for="import-output" data-i18n-text="import.output_label">Output folder</label>
      <input type="text" id="import-output" data-role="output" autocomplete="off" data-i18n-placeholder="import.output_placeholder" />
      <span class="vault-field-label" data-i18n-text="import.duplicates_label">If a note already exists</span>
      <label class="vault-copy-option"><input type="radio" name="import-dup" value="create-copy" checked /><span data-i18n-text="import.dup_copy">Create a copy</span></label>
      <label class="vault-copy-option"><input type="radio" name="import-dup" value="skip" /><span data-i18n-text="import.dup_skip">Skip it</span></label>
      <label class="vault-copy-option"><input type="radio" name="import-dup" value="update" /><span data-i18n-text="import.dup_update">Update it</span></label>
      <div class="vault-create-actions">
        <button class="settings-btn primary" data-role="start" data-i18n-text="import.start">Start import</button>
      </div>
    </div>
    <div class="vault-create-form hidden" data-role="running">
      <progress data-role="bar" max="1" value="0" style="width:100%"></progress>
      <div class="vault-field-label" data-role="status"></div>
      <div class="vault-list" data-role="live-log"></div>
      <div class="vault-create-actions">
        <button class="settings-btn danger" data-role="cancel" data-i18n-text="generic.cancel">Cancel</button>
      </div>
    </div>
    <div class="vault-create-form hidden" data-role="result">
      <div class="vault-conflict-msg" data-role="summary"></div>
      <div class="vault-create-conflict hidden" data-role="error"></div>
      <div class="vault-list" data-role="log"></div>
      <div class="vault-create-actions">
        <button class="settings-btn primary" data-role="done" data-i18n-text="import.done">Done</button>
      </div>
    </div>
  </div>`;
  document.body.appendChild(el);
  translateDOMTree(el);
  _importEl('close').addEventListener('click', () => closeImportModal());
  _importEl('done').addEventListener('click', () => closeImportModal());
  _importEl('format').addEventListener('change', _onImportFormatChange);
  _importEl('pick-file').addEventListener('click', () => _importPick('file'));
  _importEl('pick-folder').addEventListener('click', () => _importPick('folder'));
  _importEl('output').addEventListener('input', () => { _imp.outputTouched = true; });
  _importEl('start').addEventListener('click', _importStart);
  _importEl('cancel').addEventListener('click', _importCancel);
  _importWireOptions();
  return el;
}

function _importShow(section) {
  ['form', 'running', 'result'].forEach(s => _importEl(s).classList.toggle('hidden', s !== section));
}

function _importFormat(id) {
  return _imp.formats.find(f => f.id === id) || null;
}

async function openImportModal() {
  if (typeof state !== 'undefined' && !state.vaultOpen) {
    showToast(I18n.t('import.no_vault'));
    return;
  }
  if (_imp.running) { _ensureImportModal().classList.remove('hidden'); return; }
  const el = _ensureImportModal();
  _imp.picked = null;
  _imp.outputTouched = false;
  try { _imp.formats = (await api.importFormats()) || []; } catch (err) {
    showToast(`${I18n.t('import.failed')}: ${err.message || err.code}`);
    return;
  }
  await _importLoadTokenNames();
  const sel = _importEl('format');
  // Format labels are brand names from the backend (not translated), escaped.
  sel.innerHTML = `<option value="" data-i18n-text="import.detect">Detect automatically</option>` +
    _imp.formats.map(f => `<option value="${_escapeHtml(f.id)}">${_escapeHtml(f.label)}</option>`).join('');
  translateDOMTree(sel);
  sel.value = '';
  _importEl('output').value = '';
  ['note-template', 'title-template', 'attachments'].forEach(r => { _importEl(r).value = ''; });
  el.querySelector('input[name="import-dup"][value="create-copy"]').checked = true;
  _importRenderOptions(null);
  _importSyncForm();
  _importShow('form');
  el.classList.remove('hidden');
  if (!_imp.keyHandler) {
    // Escape closes only when idle: closing mid-run cancels the import, which
    // should take an explicit click.
    _imp.keyHandler = e => { if (e.key === 'Escape' && !_imp.running) closeImportModal(); };
    document.addEventListener('keydown', _imp.keyHandler);
  }
}

// Closing mid-run cancels the import: nothing else would show its outcome.
function closeImportModal() {
  if (_imp.running) {
    api.importCancel().catch(() => {});
    _imp.running = false;
  }
  _imp.runId++;
  _importDetach();
  if (_imp.keyHandler) {
    document.removeEventListener('keydown', _imp.keyHandler);
    _imp.keyHandler = null;
  }
  $('import-modal')?.classList.add('hidden');
}

function _importDetach() {
  const pending = _imp.unlisten;
  _imp.unlisten = [];
  pending.forEach(p => Promise.resolve(p).then(fn => { if (typeof fn === 'function') fn(); }).catch(() => {}));
}

function _onImportFormatChange() {
  const f = _importFormat(_importEl('format').value);
  if (f && !_imp.outputTouched) _importEl('output').value = f.defaultOutputFolder || '';
  // A pick the new format cannot read (a file for a folder-only format)
  // would only fail at run time: drop it.
  if (_imp.picked && f && !(f.picks || []).includes(_imp.picked.kind)) _imp.picked = null;
  _importRenderOptions(f);
  _importSyncForm();
}

function _importSyncForm() {
  const id = _importEl('format').value;
  const f = _importFormat(id);
  const picks = f ? f.picks || [] : ['file', 'folder'];
  const isApi = !!(f && f.tokenName);
  _importEl('source-section').classList.toggle('hidden', isApi);
  _importEl('pick-file').disabled = !picks.includes('file');
  _importEl('pick-folder').disabled = !picks.includes('folder');
  const pickedEl = _importEl('picked');
  if (!_imp.picked) {
    pickedEl.innerHTML = _escapeHtml(I18n.t('import.nothing_picked'));
  } else {
    const fmt = _importFormat(_imp.picked.detectedFormat || '');
    const line = fmt
      ? I18n.t('import.picked_detected', { name: _imp.picked.name, format: fmt.label })
      : (id ? I18n.t('import.picked', { name: _imp.picked.name })
            : I18n.t('import.picked_undetected', { name: _imp.picked.name }));
    pickedEl.innerHTML = _escapeHtml(line);
  }
  // API formats read no local source; they need a stored token instead.
  _importEl('start').disabled = isApi ? !_importHasToken(f) : !(_imp.picked && id);
}

async function _importPick(kind) {
  const format = _importEl('format').value || null;
  let res;
  try { res = await api.importPickSource(format, kind); } catch (err) {
    showToast(`${I18n.t('import.failed')}: ${err.message || err.code}`);
    return;
  }
  if (!res) return; // cancelled
  _imp.picked = { name: res.name || '', detectedFormat: res.detectedFormat || null, kind };
  const det = _importFormat(_imp.picked.detectedFormat || '');
  if (!format && det) {
    _importEl('format').value = det.id;
    if (!_imp.outputTouched) _importEl('output').value = det.defaultOutputFolder || '';
    _importRenderOptions(det);
  }
  _importSyncForm();
}

async function _importStart() {
  const format = _importEl('format').value;
  const f = _importFormat(format);
  if (!format || _importEl('start').disabled) return;
  const dup = document.querySelector('#import-modal input[name="import-dup"]:checked');
  const options = {
    outputFolder: _importEl('output').value.trim(),
    duplicates: dup ? dup.value : 'create-copy',
    ..._importCollectOptions(f),
  };
  const runId = ++_imp.runId;
  _imp.running = true;
  _imp.liveLog = [];
  _importEl('bar').removeAttribute('value'); // indeterminate until the first event
  _importEl('status').innerHTML = _escapeHtml(I18n.t('import.starting'));
  _importEl('live-log').innerHTML = '';
  _importEl('cancel').disabled = false;
  _importShow('running');
  _imp.unlisten = [
    api.onImportProgress(p => { if (runId === _imp.runId) _importOnProgress(p); }),
    api.onImportLog(p => { if (runId === _imp.runId) _importOnLog(p); }),
  ];
  let result = null;
  let failure = null;
  const vaultId = typeof state !== 'undefined' ? state.activeVaultId : null;
  try { result = await api.importRun(format, options); } catch (err) { failure = err; }
  const s = (result && result.stats) || {};
  const wrote = (s.notes || 0) + (s.attachments || 0) > 0;
  if (runId !== _imp.runId) {
    // Closed meanwhile, which cancels the run. What was written until then is
    // on disk, and nothing else would show it (see below).
    if ((wrote || failure) && (typeof state === 'undefined' || state.activeVaultId === vaultId)) await _importReloadTree();
    return;
  }
  _imp.running = false;
  _importDetach();
  _importRenderResult(result, failure);
  if (wrote) await _importReloadTree();
}

// Our own writes are echo-suppressed for the watcher, so the tree would not
// show the imported files until something else refreshed it.
async function _importReloadTree() {
  if (typeof reloadVaultTree !== 'function') return;
  try { await reloadVaultTree(); } catch (_) { /* best effort; the files are on disk */ }
}

function _importCancel() {
  _importEl('cancel').disabled = true;
  _importEl('status').innerHTML = _escapeHtml(I18n.t('import.cancelling'));
  api.importCancel().catch(() => {});
}

function _importOnProgress(p) {
  if (!p) return;
  const bar = _importEl('bar');
  const total = Number(p.total) || 0;
  const current = Number(p.current) || 0;
  if (total > 0) {
    bar.max = total;
    bar.value = Math.min(current, total);
  }
  const counts = total > 0 ? `${current} / ${total}` : String(current);
  const status = p.status ? `${counts} · ${p.status}` : counts;
  _importEl('status').innerHTML = _escapeHtml(status);
}

// Engine messages with a code are per-item successes (noise); uncoded ones
// are notes for the user ("no bases matched", ...) and are shown.
function _importShowsEntry(e) {
  return !!e && (e.outcome !== 'message' || !e.code);
}

function _importOnLog(entry) {
  if (!_importShowsEntry(entry)) return;
  _imp.liveLog.push(entry);
  _importEl('live-log').insertAdjacentHTML('beforeend', _importLogRow(entry));
}

function _importLogRow(e) {
  const key = e.outcome === 'failed' ? 'import.outcome_failed'
    : e.outcome === 'skipped' ? 'import.outcome_skipped' : 'import.outcome_message';
  const reason = e.reason ? `<span class="vault-row-path">${_escapeHtml(e.reason)}</span>` : '';
  return `<div class="vault-row import-log-row" data-outcome="${_escapeHtml(e.outcome)}">
      <div class="vault-row-main">
        <span class="vault-row-name">${_escapeHtml(I18n.t(key))}: ${_escapeHtml(e.name || '')}</span>
        ${reason}
      </div>
    </div>`;
}

function _importRenderResult(result, failure) {
  _importShow('result');
  const errEl = _importEl('error');
  const summary = _importEl('summary');
  const logEl = _importEl('log');
  logEl.innerHTML = '';
  if (failure) {
    // Rejected before running: nothing was imported.
    const msg = failure.code === 'AlreadyExists'
      ? I18n.t('import.already_running')
      : `${I18n.t('import.failed')}: ${failure.message || failure.code}`;
    summary.innerHTML = '';
    errEl.innerHTML = _escapeHtml(msg);
    errEl.classList.remove('hidden');
    return;
  }
  const s = (result && result.stats) || {};
  const key = s.cancelled ? 'import.summary_cancelled' : 'import.summary';
  summary.innerHTML = _escapeHtml(I18n.t(key, {
    notes: s.notes || 0, attachments: s.attachments || 0,
    skipped: s.skipped || 0, failed: s.failed || 0,
  }));
  if (result && result.error) {
    // Fatal error after a partial import: the counts above are real.
    errEl.innerHTML = _escapeHtml(`${I18n.t('import.error_partial')}: ${result.error}`);
    errEl.classList.remove('hidden');
  } else {
    errEl.innerHTML = '';
    errEl.classList.add('hidden');
  }
  const items = ((result && result.log) || []).filter(_importShowsEntry);
  let html = items.map(_importLogRow).join('');
  const more = Number(result && result.logTruncated) || 0;
  if (more > 0) {
    html += `<div class="vault-empty">${_escapeHtml(I18n.t('import.more', { count: more }))}</div>`;
  }
  logEl.innerHTML = html;
}
