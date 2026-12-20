/* ═══════════════════════════════════════════════════════
   JASPER UI — sync_ui.js
   Sync in the status bar: how this vault's sync is doing, a menu for it,
   the sync log and the deleted files. Loaded right after file_recovery.js.
   Nothing here shows in a build without the `sync` feature.
   ═══════════════════════════════════════════════════════ */

'use strict';

// What the sync thread last reported for this vault (SyncStatus), or null
// with no vault open.
const _syncUi = { available: false, status: null, started: false, asked: 0 };

// The pauses the engine stops on by itself. Resuming past one takes an
// explicit "anyway", which is its own menu entry.
const _SYNC_GUARDS = ['empty-vault', 'mass-deletion'];
const _SYNC_PAUSES = ['user', ..._SYNC_GUARDS, 'error'];

function syncAvailable() {
  return _syncUi.available;
}

// A vault is open and syncs with a remote.
function syncConnected() {
  return !!(_syncUi.status && _syncUi.status.phase !== 'off');
}

// Asked once at startup. Without the feature nothing of sync is shown, and
// the other functions here stay inert.
async function initSyncUi() {
  if (_syncUi.started || !window.__TAURI__) return;
  _syncUi.started = true;
  const caps = await api.syncCapabilities();
  _syncUi.available = !!(caps && caps.available);
  if (!_syncUi.available) return;
  document.querySelector('.settings-nav-item[data-tab="sync"]')?.classList.remove('hidden');
  api.onSyncStatus(_applySyncStatus);
  refreshSyncStatus();
}

// Ask the sync thread how things stand: on every vault open and close, and
// after anything that changed sync.
async function refreshSyncStatus() {
  if (!syncAvailable()) return;
  const asked = ++_syncUi.asked;
  let status = null;
  try { status = await api.syncStatus(); } catch (_) { status = null; }
  // Another ask went out while this answer was on its way: that one wins.
  if (asked === _syncUi.asked) _applySyncStatus(status);
}

function _applySyncStatus(status) {
  _syncUi.status = status && status.phase !== 'off' ? status : null;
  const shown = _syncUi.status;
  const btn = document.getElementById('sync-status-btn');
  if (btn) {
    btn.classList.toggle('hidden', !shown);
    btn.classList.toggle('syncing', !!shown && shown.phase === 'syncing');
    // The button's own words now, so the generic tooltip stops re-applying.
    btn.removeAttribute('data-i18n-title');
    btn.removeAttribute('data-i18n-aria-label');
    const label = shown ? syncStatusLabel(shown) : I18n.t('status.sync');
    btn.title = label;
    btn.setAttribute('aria-label', label);
  }
  const log = document.getElementById('sync-log-modal');
  if (log && !log.classList.contains('hidden')) _renderSyncLog(log);
  if (typeof _syncStatusChanged === 'function') _syncStatusChanged(shown);
}

// Pure: the one line the status bar shows for a status. Exposed for tests.
function syncStatusLabel(status) {
  if (status.phase === 'syncing') return I18n.t('sync.status.syncing');
  if (status.phase === 'paused') {
    return I18n.t('sync.status.paused') + ' — ' + syncPauseLabel(status.pause_reason);
  }
  if (status.phase === 'error') return I18n.t('sync.status.error');
  if (!Number(status.last_sync_ms)) return I18n.t('sync.status.waiting');
  return I18n.t('sync.status.synced', { time: syncRelativeTime(status.last_sync_ms) });
}

// Pure. `reason` is one of the engine's own codes; anything else reads as
// the error pause, as the backend already narrows it to be.
function syncPauseLabel(reason) {
  return I18n.t('sync.pause.' + (_SYNC_PAUSES.includes(reason) ? reason : 'error'));
}

// Pure: how long ago, in words, for anything under a day; else the date.
function syncRelativeTime(ms) {
  const at = Number(ms);
  if (!at) return '';
  const ago = Math.max(0, Date.now() - at);
  if (ago < 60 * 1000) return I18n.t('sync.time.just_now');
  if (ago < 60 * 60 * 1000) return I18n.t('sync.time.minutes_ago', { count: Math.floor(ago / 60000) });
  if (ago < 24 * 60 * 60 * 1000) return I18n.t('sync.time.hours_ago', { count: Math.floor(ago / 3600000) });
  return _formatSnapshotTime(at);
}

// Text for a failed sync command. The backend's own messages are shown as
// they are; a rejected password gets a line of its own.
function syncErrorMessage(err) {
  if (err && err.code === 'Unauthorized') return I18n.t('sync.error.unauthorized');
  return String(err && err.message || err);
}

// Run one sync command. Its answer is the new status; a failure is a toast.
async function syncAction(run) {
  try {
    _applySyncStatus(await run());
  } catch (err) {
    showToast(syncErrorMessage(err));
  }
}

// ── Menu ─────────────────────────────────────────────────

function openSyncMenu(btn) {
  const status = _syncUi.status;
  if (!status) return;
  const r = btn && btn.getBoundingClientRect ? btn.getBoundingClientRect() : null;
  const x = r ? r.right : window.innerWidth - 12;
  const y = r ? r.top - 4 : window.innerHeight - 12;
  const flip = () => {
    // The button sits in the status bar: open upwards from it, and leave
    // the bar in view. showContextMenu only stops a menu leaving the window.
    const menu = document.getElementById('context-menu');
    if (r && menu) menu.style.top = Math.max(8, r.top - menu.offsetHeight - 4) + 'px';
  };
  const paused = status.phase === 'paused';
  // A pause the engine stopped on comes back at once unless it is approved.
  const guard = paused && _SYNC_GUARDS.includes(status.pause_reason);
  showContextMenu(x, y, [
    { label: syncStatusLabel(status), disabled: true },
    null,
    { label: I18n.t('sync.sync_now'), action: () => syncAction(() => api.syncNow()) },
    paused
      ? guard
        ? { label: I18n.t('sync.resume_anyway'), action: () => syncAction(() => api.syncResume(status.pause_reason)) }
        : { label: I18n.t('sync.resume'), action: () => syncAction(() => api.syncResume()) }
      : { label: I18n.t('sync.pause'), action: () => syncAction(() => api.syncPause(true)) },
    null,
    { label: I18n.t('sync.log'), action: () => openSyncLog() },
    { label: I18n.t('sync.deleted_files'), action: () => openDeletedFiles() },
    { label: I18n.t('sync.settings'), action: () => openSettings('sync') },
  ]);
  flip();
}

// ── Sync log ─────────────────────────────────────────────

function openSyncLog() {
  const el = _syncShell('sync-log-modal', 'sync.log.title');
  el.classList.remove('hidden');
  _renderSyncLog(el);
}

// Pure: one entry of the sync log in words. `code` is one of the engine's
// own; a code this build has no words for is shown raw. Exposed for tests.
function _syncLogText(entry) {
  const vars = {
    path: entry.path || '',
    detail: entry.detail || '',
    count: entry.count == null ? '' : entry.count,
  };
  if (entry.code === 'paused') vars.detail = syncPauseLabel(entry.detail);
  const key = 'sync.log.' + entry.code;
  const text = I18n.t(key, vars);
  return text === key ? [entry.code, vars.path, vars.detail].filter(Boolean).join(' ') : text;
}

function _renderSyncLog(el) {
  const body = el.querySelector('[data-role="body"]');
  const entries = (_syncUi.status && Array.isArray(_syncUi.status.log)) ? _syncUi.status.log : [];
  body.textContent = '';
  if (!entries.length) {
    body.textContent = I18n.t('sync.log.empty');
    return;
  }
  // Newest on top.
  for (let i = entries.length - 1; i >= 0; i--) {
    const entry = entries[i];
    const row = document.createElement('div');
    row.className = 'sync-log-row' + (entry.error ? ' is-error' : '');
    const time = document.createElement('span');
    time.className = 'sync-log-time';
    time.textContent = _formatSnapshotTime(entry.ts);
    row.appendChild(time);
    row.appendChild(document.createTextNode(_syncLogText(entry)));
    body.appendChild(row);
  }
}

// ── Deleted files ────────────────────────────────────────

const _deleted = { files: [], shown: 0 };
const DELETED_STEP = 50;

async function openDeletedFiles() {
  const el = _syncShell('sync-deleted-modal', 'sync.deleted.title');
  const body = el.querySelector('[data-role="body"]');
  el.classList.remove('hidden');
  body.textContent = I18n.t('sync.loading');
  body.onclick = _onDeletedClick;
  try {
    const page = await api.syncDeleted();
    _deleted.files = page && Array.isArray(page.files) ? page.files : [];
  } catch (err) {
    _deleted.files = [];
    body.textContent = syncErrorMessage(err);
    return;
  }
  _deleted.shown = DELETED_STEP;
  _renderDeleted(el);
}

// `shown` is how many rows were asked for. Only "Show more" moves it, so a
// restore drawing the list again reveals nothing further.
function _renderDeleted(el) {
  const body = el.querySelector('[data-role="body"]');
  body.textContent = '';
  if (!_deleted.files.length) {
    body.textContent = I18n.t('sync.deleted.empty');
    return;
  }
  const shown = Math.min(_deleted.files.length, _deleted.shown);
  _deleted.files.slice(0, shown).forEach(file => body.appendChild(_deletedRow(file)));
  if (shown < _deleted.files.length) {
    const more = document.createElement('button');
    more.className = 'settings-btn sync-show-more';
    more.textContent = I18n.t('sync.deleted.show_more');
    more.addEventListener('click', () => { _deleted.shown += DELETED_STEP; _renderDeleted(el); });
    body.appendChild(more);
  }
}

// One deleted file. The path and the device name come from the remote, so
// they go in through textContent only.
function _deletedRow(file) {
  const row = document.createElement('div');
  row.className = 'sync-deleted-row';
  const info = document.createElement('div');
  info.className = 'sync-deleted-info';
  const path = document.createElement('div');
  path.className = 'sync-deleted-path';
  path.textContent = String(file.path || '');
  path.title = String(file.path || '');
  const meta = document.createElement('div');
  meta.className = 'sync-deleted-meta';
  meta.textContent = I18n.t('sync.deleted.deleted', { time: _formatSnapshotTime(file.deleted_ms) });
  if (file.device) meta.textContent += ' ' + I18n.t('sync.deleted.by', { device: file.device });
  info.appendChild(path);
  info.appendChild(meta);
  const restore = document.createElement('button');
  restore.className = 'settings-btn';
  restore.dataset.rel = String(file.path || '');
  restore.textContent = I18n.t('sync.deleted.restore');
  row.appendChild(info);
  row.appendChild(restore);
  return row;
}

async function _onDeletedClick(e) {
  const btn = e.target.closest('button[data-rel]');
  if (!btn) return;
  // Two-step confirm: a file of that name may have been made since.
  if (btn.dataset.armed !== '1') {
    btn.dataset.armed = '1';
    btn.textContent = I18n.t('sync.deleted.restore_confirm');
    return;
  }
  btn.disabled = true;
  const rel = btn.dataset.rel;
  try {
    await api.syncRestoreDeleted(rel);
  } catch (err) {
    btn.disabled = false;
    btn.dataset.armed = '';
    btn.textContent = I18n.t('sync.deleted.restore');
    showToast(syncErrorMessage(err));
    return;
  }
  showToast(I18n.t('sync.deleted.restored', { path: rel }));
  if (typeof reloadVaultTree === 'function') reloadVaultTree();
  // Back on disk, so it is no longer deleted. The next cycle sends it.
  _deleted.files = _deleted.files.filter(file => file.path !== rel);
  _renderDeleted(document.getElementById('sync-deleted-modal'));
}

// ── Shell ────────────────────────────────────────────────

// Close the two dialogs (Escape, events.js).
function closeSyncDialogs() {
  document.getElementById('sync-log-modal')?.classList.add('hidden');
  document.getElementById('sync-deleted-modal')?.classList.add('hidden');
}

// A dialog with a title and a scrollable body. The markup is this file's
// own; nothing from the vault or the remote reaches an innerHTML.
function _syncShell(id, titleKey) {
  let el = document.getElementById(id);
  if (el) return el;
  el = document.createElement('div');
  el.className = 'modal-overlay hidden sync-modal-overlay';
  el.id = id;
  el.setAttribute('role', 'dialog');
  el.setAttribute('aria-modal', 'true');
  el.setAttribute('aria-labelledby', id + '-title');
  el.innerHTML = `
    <div class="modal sync-modal">
      <button class="modal-close" data-sync-close title="${_escapeHtml(I18n.t('generic.close'))}" aria-label="${_escapeHtml(I18n.t('generic.close'))}" data-i18n-title="generic.close" data-i18n-aria-label="generic.close">×</button>
      <h2 class="sync-modal-title" id="${id}-title" data-i18n-text="${titleKey}"></h2>
      <div class="sync-modal-body" data-role="body"></div>
    </div>`;
  document.body.appendChild(el);
  el.addEventListener('click', e => {
    if (e.target === e.currentTarget || e.target.closest('[data-sync-close]')) el.classList.add('hidden');
  });
  translateDOMTree(el);
  return el;
}
