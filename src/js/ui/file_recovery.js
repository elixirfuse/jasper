/* ═══════════════════════════════════════════════════════
   JASPER UI — file_recovery.js
   File Recovery core plugin UI: the list of every note with local
   snapshots (commands/recovery.rs) in a modal it shares with the history
   of one file (version_history.js), plus its Settings -> Files controls
   (interval, retention, view, clear).

   Opened without a path the modal shows the file list; with one, that
   file's history. Restore is a two-step button; the backend
   force-snapshots the current content before restoring, so a restore is
   itself recoverable. Snapshot text is shown with textContent only
   (never innerHTML).
   ═══════════════════════════════════════════════════════ */

'use strict';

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
        <div class="file-recovery-heading">
          <h2 class="file-recovery-title" id="file-recovery-title"></h2>
          <div class="file-recovery-subtitle" data-role="subtitle"></div>
        </div>
      </div>
      <div class="file-recovery-body">
        <div class="file-recovery-list" role="listbox" data-role="list"></div>
        <div class="file-recovery-preview" data-role="preview"></div>
      </div>
      <div class="file-recovery-footer">
        <button class="settings-btn hidden" data-recovery="diff" aria-pressed="false"></button>
        <button class="settings-btn" data-recovery="copy" data-i18n-text="file_recovery.copy">${_escapeHtml(I18n.t('file_recovery.copy'))}</button>
        <button class="settings-btn primary" data-recovery="restore"></button>
      </div>
    </div>`;
  document.body.appendChild(el);
  el.addEventListener('click', _onRecoveryClick);
  el.addEventListener('keydown', _onRecoveryKeydown);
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
  if (path) await openVersionHistory(path);
  else await _showRecoveryFiles();
}

function _onRecoveryKeydown(e) {
  if (e.key === 'Escape') { closeFileRecovery(); return; }
  // A focused version row is picked with the keyboard like a list item.
  const row = e.target.closest('[data-recovery-index]');
  if (row && (e.key === 'Enter' || e.key === ' ')) {
    e.preventDefault();
    _selectVersion(Number(row.dataset.recoveryIndex));
  }
}

// Show or hide the footer with its preview. `canRestore` is false for a
// version that cannot be put back, or with nothing selected.
function _recoveryFooter(visible, canRestore) {
  const el = _recoveryModal();
  el.querySelector('.file-recovery-footer').classList.toggle('hidden', !visible);
  el.querySelector('.file-recovery-preview').classList.toggle('hidden', !visible);
  _history.armed = false;
  const restore = el.querySelector('[data-recovery="restore"]');
  restore.textContent = I18n.t('file_recovery.restore');
  restore.disabled = !canRestore;
}

// Pure: locale-aware timestamp label. Exposed for tests.
function _formatSnapshotTime(ts) {
  try { return new Date(Number(ts)).toLocaleString(I18n.currentLocale || undefined); } catch (_) { return String(ts); }
}

async function _showRecoveryFiles() {
  const el = _recoveryModal();
  _history.path = null;
  _history.selectedIndex = -1;
  el.querySelector('#file-recovery-title').textContent = I18n.t('file_recovery.title');
  el.querySelector('[data-role="subtitle"]').textContent = '';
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

async function _onRecoveryClick(e) {
  const t = e.target;
  if (t === e.currentTarget || t.closest('[data-recovery="close"]')) { closeFileRecovery(); return; }
  if (t.closest('[data-recovery="back"]')) { _showRecoveryFiles(); return; }
  const fileRow = t.closest('[data-recovery-path]');
  if (fileRow) { openVersionHistory(fileRow.dataset.recoveryPath); return; }
  const versionRow = t.closest('[data-recovery-index]');
  if (versionRow) { _selectVersion(Number(versionRow.dataset.recoveryIndex)); return; }
  if (t.closest('[data-recovery="diff"]')) { _toggleHistoryDiff(); return; }
  if (t.closest('[data-recovery="more"]')) { _loadHistory(false); return; }
  if (t.closest('[data-recovery="copy"]')) {
    const text = _recoveryModal().querySelector('[data-role="preview"]').textContent;
    try { await navigator.clipboard.writeText(text); showToast(I18n.t('file_recovery.copied')); } catch (_) { /* clipboard denied */ }
    return;
  }
  const restore = t.closest('[data-recovery="restore"]');
  if (!restore || restore.disabled || !_history.path) return;
  // Two-step confirm: first click arms, second restores.
  if (!_history.armed) {
    _history.armed = true;
    restore.textContent = I18n.t('file_recovery.restore_confirm');
    return;
  }
  await _restoreSelected();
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
