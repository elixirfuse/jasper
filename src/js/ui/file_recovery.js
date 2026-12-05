/* ═══════════════════════════════════════════════════════
   JASPER UI — file_recovery.js
   File Recovery core plugin UI: a history viewer for the local snapshots the
   backend takes on save (commands/recovery.rs), plus its Settings -> Files
   controls (interval, retention, view, clear).

   The modal has two modes: a file list (every note with snapshots) and a
   per-file snapshot list with a plain-text preview. Restore is a two-step
   button; the backend force-snapshots the current content before restoring,
   so a restore is itself recoverable. Snapshot text is shown with
   textContent only (never innerHTML).
   ═══════════════════════════════════════════════════════ */

'use strict';

const _recovery = { path: null, snapshots: [], selectedTs: null, armed: false };

function _recoveryModal() {
  let el = document.getElementById('file-recovery-modal');
  if (el) return el;
  el = document.createElement('div');
  el.className = 'modal-overlay hidden';
  el.id = 'file-recovery-modal';
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.setAttribute('aria-labelledby', 'file-recovery-title');
  el.innerHTML = `
    <div class="modal file-recovery-modal">
      <button class="modal-close" data-recovery="close" data-i18n-title="generic.close" data-i18n-aria-label="generic.close" title="${_escapeHtml(I18n.t('generic.close'))}" aria-label="${_escapeHtml(I18n.t('generic.close'))}">×</button>
      <div class="file-recovery-header">
        <button class="settings-btn file-recovery-back hidden" data-recovery="back" data-i18n-text="file_recovery.all_files">${_escapeHtml(I18n.t('file_recovery.all_files'))}</button>
        <h2 class="file-recovery-title" id="file-recovery-title"></h2>
      </div>
      <div class="file-recovery-body">
        <div class="file-recovery-list" role="listbox" data-role="list"></div>
        <pre class="file-recovery-preview" data-role="preview"></pre>
      </div>
      <div class="file-recovery-footer">
        <button class="settings-btn" data-recovery="copy" data-i18n-text="file_recovery.copy">${_escapeHtml(I18n.t('file_recovery.copy'))}</button>
        <button class="settings-btn primary" data-recovery="restore"></button>
      </div>
    </div>`;
  document.body.appendChild(el);
  el.addEventListener('click', _onRecoveryClick);
  el.addEventListener('keydown', e => { if (e.key === 'Escape') closeFileRecovery(); });
  return el;
}

function closeFileRecovery() {
  document.getElementById('file-recovery-modal')?.classList.add('hidden');
}

// Entry point: a vault path opens that file's history; otherwise the list of
// every file with snapshots.
async function openFileRecovery(path) {
  const el = _recoveryModal();
  el.classList.remove('hidden');
  if (path) await _showFileSnapshots(path);
  else await _showRecoveryFiles();
}

function _recoveryFooter(visible) {
  const el = _recoveryModal();
  el.querySelector('.file-recovery-footer').classList.toggle('hidden', !visible);
  el.querySelector('.file-recovery-preview').classList.toggle('hidden', !visible);
  const restore = el.querySelector('[data-recovery="restore"]');
  _recovery.armed = false;
  restore.textContent = I18n.t('file_recovery.restore');
  restore.disabled = _recovery.selectedTs == null;
}

// Pure: locale-aware timestamp label. Exposed for tests.
function _formatSnapshotTime(ts) {
  try { return new Date(Number(ts)).toLocaleString(I18n.currentLocale || undefined); } catch (_) { return String(ts); }
}

async function _showRecoveryFiles() {
  const el = _recoveryModal();
  _recovery.path = null;
  _recovery.selectedTs = null;
  el.querySelector('#file-recovery-title').textContent = I18n.t('file_recovery.title');
  el.querySelector('.file-recovery-back').classList.add('hidden');
  _recoveryFooter(false);
  const list = el.querySelector('[data-role="list"]');
  let files = [];
  try { files = await api.listRecoveryFiles(); } catch (_) { files = []; }
  if (!files.length) {
    list.innerHTML = `<div class="empty-state">${_escapeHtml(I18n.t('file_recovery.empty'))}</div>`;
    return;
  }
  list.innerHTML = files.map(f =>
    `<div class="file-recovery-item" role="option" tabindex="0" data-recovery-path="${_escapeHtml(f.path)}">` +
    `<span class="file-recovery-item-label">${_escapeHtml(f.path)}</span>` +
    `<span class="count-item-badge">${Number(f.count) || 0}</span></div>`).join('');
}

async function _showFileSnapshots(path) {
  const el = _recoveryModal();
  _recovery.path = path;
  _recovery.selectedTs = null;
  el.querySelector('#file-recovery-title').textContent = path;
  el.querySelector('.file-recovery-back').classList.remove('hidden');
  const list = el.querySelector('[data-role="list"]');
  const preview = el.querySelector('[data-role="preview"]');
  preview.textContent = '';
  let snaps = [];
  try { snaps = await api.listFileSnapshots(path); } catch (_) { snaps = []; }
  _recovery.snapshots = snaps;
  _recoveryFooter(snaps.length > 0);
  if (!snaps.length) {
    list.innerHTML = `<div class="empty-state">${_escapeHtml(I18n.t('file_recovery.no_snapshots'))}</div>`;
    return;
  }
  list.innerHTML = snaps.map(s =>
    `<div class="file-recovery-item" role="option" tabindex="0" aria-selected="false" data-recovery-ts="${Number(s.ts)}">` +
    `<span class="file-recovery-item-label">${_escapeHtml(_formatSnapshotTime(s.ts))}</span></div>`).join('');
  await _selectSnapshot(snaps[0].ts);
}

async function _selectSnapshot(ts) {
  const el = _recoveryModal();
  _recovery.selectedTs = Number(ts);
  el.querySelectorAll('[data-recovery-ts]').forEach(r => {
    const on = Number(r.dataset.recoveryTs) === _recovery.selectedTs;
    r.classList.toggle('active', on);
    r.setAttribute('aria-selected', String(on));
  });
  _recoveryFooter(true);
  const preview = el.querySelector('[data-role="preview"]');
  try {
    preview.textContent = await api.readFileSnapshot(_recovery.path, _recovery.selectedTs);
  } catch (err) {
    preview.textContent = String(err && err.message || err);
  }
}

async function _onRecoveryClick(e) {
  const t = e.target;
  if (t === e.currentTarget || t.closest('[data-recovery="close"]')) { closeFileRecovery(); return; }
  if (t.closest('[data-recovery="back"]')) { _showRecoveryFiles(); return; }
  const fileRow = t.closest('[data-recovery-path]');
  if (fileRow) { _showFileSnapshots(fileRow.dataset.recoveryPath); return; }
  const snapRow = t.closest('[data-recovery-ts]');
  if (snapRow) { _selectSnapshot(snapRow.dataset.recoveryTs); return; }
  if (t.closest('[data-recovery="copy"]')) {
    const text = _recoveryModal().querySelector('[data-role="preview"]').textContent;
    try { await navigator.clipboard.writeText(text); showToast(I18n.t('file_recovery.copied')); } catch (_) { /* clipboard denied */ }
    return;
  }
  const restore = t.closest('[data-recovery="restore"]');
  if (restore && _recovery.path && _recovery.selectedTs != null) {
    // Two-step confirm: first click arms, second restores.
    if (!_recovery.armed) {
      _recovery.armed = true;
      restore.textContent = I18n.t('file_recovery.restore_confirm');
      return;
    }
    try {
      await api.restoreFileSnapshot(_recovery.path, _recovery.selectedTs);
      showToast(I18n.t('file_recovery.restored'));
      _refreshOpenTabsFor(_recovery.path);
      await _showFileSnapshots(_recovery.path);
    } catch (err) {
      showToast(String(err && err.message || err));
      _recoveryFooter(true);
    }
  }
}

// After a restore, reload clean open tabs showing that file (the restore's
// own watcher event is echo-suppressed, so nothing else will).
function _refreshOpenTabsFor(path) {
  if (!state.workspace || typeof _refreshCleanTabFromDisk !== 'function') return;
  for (const leafId of getAllLeafIds(state.workspace.root)) {
    const leaf = findNodeById(state.workspace.root, leafId);
    for (const t of (leaf && leaf.tabs) || []) {
      if (t.path === path && !t.dirty) _refreshCleanTabFromDisk(leaf, t);
    }
  }
}

// ── Settings -> Files -> File recovery ─────────────────────
async function _initFileRecoverySettings() {
  const interval = document.getElementById('file-recovery-interval');
  const keep = document.getElementById('file-recovery-keep');
  if (!interval || !keep || !window.__TAURI__) return;
  try {
    const s = await api.getFileRecoverySettings();
    interval.value = s.interval_minutes;
    keep.value = s.keep_days;
  } catch (_) { /* leave defaults */ }
}

function bindFileRecoveryEvents() {
  document.addEventListener('change', async e => {
    if (!e.target.closest || !e.target.closest('#file-recovery-interval, #file-recovery-keep')) return;
    const interval = document.getElementById('file-recovery-interval');
    const keep = document.getElementById('file-recovery-keep');
    try {
      const saved = await api.setFileRecoverySettings({
        interval_minutes: Number(interval.value) || 5,
        keep_days: Number(keep.value) || 7,
      });
      // Reflect the backend clamp so the field never shows an unsaved value.
      interval.value = saved.interval_minutes;
      keep.value = saved.keep_days;
    } catch (err) { showToast(String(err && err.message || err)); }
  });
  document.addEventListener('click', async e => {
    if (!e.target.closest) return;
    if (e.target.closest('#file-recovery-view')) openFileRecovery(null);
    const clear = e.target.closest('#file-recovery-clear');
    if (clear) {
      if (clear.dataset.armed !== '1') {
        clear.dataset.armed = '1';
        clear.textContent = I18n.t('file_recovery.clear_confirm');
        return;
      }
      clear.dataset.armed = '';
      clear.textContent = I18n.t('file_recovery.clear');
      try { await api.clearFileRecovery(); showToast(I18n.t('file_recovery.cleared')); } catch (err) { showToast(String(err && err.message || err)); }
    }
  });
}
