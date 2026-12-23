/* ═══════════════════════════════════════════════════════
   JASPER UI — updater.js
   Self-updater check, settings status reflection, and
   explicit user-consent install modal (EH-0010).
   ═══════════════════════════════════════════════════════ */

'use strict';

let _pendingUpdate = null;
let _updateStatus = null;
let _updateInstalling = false;

function _isMainTauriWindow() {
  if (!window.__TAURI__) return false;
  const winApi = window.__TAURI__.window;
  if (winApi && typeof winApi.getCurrentWindow === 'function') {
    try {
      return winApi.getCurrentWindow().label === 'main';
    } catch (_) {
      return false;
    }
  }
  return true;
}

function syncUpdateSettingsUi() {
  const checkBtn = $('setting-check-update');
  const installBtn = $('setting-install-update');
  const statusEl = $('setting-update-status');

  if (checkBtn) {
    checkBtn.disabled = !!(_updateStatus && _updateStatus.kind === 'checking');
  }
  if (installBtn) {
    installBtn.classList.toggle('hidden', !_pendingUpdate);
    installBtn.disabled = _updateInstalling;
  }
  if (statusEl) {
    if (!_updateStatus) {
      statusEl.textContent = I18n.t('settings.general.check_updates_desc');
    } else if (_updateStatus.kind === 'checking') {
      statusEl.textContent = I18n.t('updater.checking');
    } else if (_updateStatus.kind === 'up-to-date') {
      statusEl.textContent = I18n.t('updater.up_to_date');
    } else if (_updateStatus.kind === 'available' && _updateStatus.info) {
      statusEl.textContent = I18n.t('updater.available', {
        version: _updateStatus.info.version || '',
      });
    } else if (_updateStatus.kind === 'error') {
      statusEl.textContent = I18n.t('updater.failed', {
        message: _updateStatus.message || '',
      });
    }
  }
}

function showUpdateDialog(info) {
  if (!info) return;
  const dialog = $('update-dialog');
  if (!dialog) return;

  const msgEl = $('update-dialog-message');
  if (msgEl) {
    msgEl.textContent = I18n.t('updater.dialog_message', {
      version: info.version || '',
      current: info.currentVersion || '',
    });
  }

  const notesEl = $('update-dialog-notes');
  if (notesEl) {
    const notes = typeof info.notes === 'string' ? info.notes.trim() : '';
    notesEl.textContent = notes;
    notesEl.classList.toggle('hidden', !notes);
  }

  const laterBtn = $('update-dialog-later');
  const installBtn = $('update-dialog-install');
  if (laterBtn) laterBtn.disabled = false;
  if (installBtn) {
    installBtn.disabled = false;
    installBtn.textContent = I18n.t('updater.install_btn');
  }

  dialog.classList.remove('hidden');
}

function closeUpdateDialog() {
  if (_updateInstalling) return;
  $('update-dialog')?.classList.add('hidden');
}

function openPendingUpdateDialog() {
  if (_pendingUpdate) {
    showUpdateDialog(_pendingUpdate);
  }
}

// ── Saving before the restart ────────────────────────────
// Installing ends the app without asking any window to save, so every vault
// window goes through what closing it would do (registerCloseFlush).

// This window and its pop-outs. After false (the user kept text that cannot be
// saved) or an error the pop-outs are open again; after true the caller opens
// them if nothing restarts. Opening them twice would show each one twice.
async function _savedForRestart() {
  if (typeof closePopouts === 'function' && !(await closePopouts())) throw { message: I18n.t('toast.popout_unsaved') };
  if (typeof flushAllDebouncedSaves === 'function') await flushAllDebouncedSaves();
  if (typeof _confirmDiscardUnsaved !== 'function' || (await _confirmDiscardUnsaved())) return true;
  if (typeof reopenPopouts === 'function') reopenPopouts();
  return false;
}

// How long another window may stay silent before it counts as hung.
const RESTART_REPLY_MS = 5000;

// 'saved', 'kept', or 'stuck' (no answer).
async function _askWindowToSave(label) {
  const events = window.__TAURI__.event;
  let stop = [];
  try {
    return await new Promise((resolve, reject) => {
      const silent = setTimeout(() => resolve('stuck'), RESTART_REPLY_MS);
      Promise.all([
        events.listen('app://restart-reply', ({ payload }) => {
          if (!payload || payload.label !== label) return;
          clearTimeout(silent); // from here on it saves, or its user is being asked
          if (payload.phase !== 'saving') resolve(payload.phase);
        }),
        // Its user closed it instead, which saves as well.
        events.listen('tauri://destroyed', () => resolve('saved'), { target: { kind: 'WebviewWindow', label } }),
      ]).then(offs => { stop = offs; return events.emitTo(label, 'app://save-for-restart'); }).catch(reject);
    });
  } finally {
    stop.forEach(off => off());
  }
}

// One window at a time, so at most one question is on screen.
async function _otherWindowsSaved() {
  const all = window.__TAURI__?.window?.getAllWindows;
  if (typeof all !== 'function') return true;
  for (const { label } of await all()) {
    if (!label.startsWith('vault-')) continue;
    const answer = await _askWindowToSave(label);
    if (answer === 'stuck' ? !(await _askToDropPopouts()) : answer !== 'saved') return false;
  }
  return true;
}

// The other side, in every vault window.
function registerRestartListeners() {
  const t = window.__TAURI__;
  if (!t || !t.event || !t.window) return;
  const say = phase => t.event.emitTo('main', 'app://restart-reply', { label: t.window.getCurrentWindow().label, phase })
    .catch(err => console.warn('[updater] restart reply failed:', err));
  let saved = false;
  listenThisWindow('app://save-for-restart', async () => {
    say('saving');
    saved = false;
    try { saved = await _savedForRestart(); } catch (err) { console.warn('[updater] saving for the restart failed:', err); }
    say(saved ? 'saved' : 'kept');
  });
  // No restart after all: the pop-outs closed for it come back.
  listenThisWindow('app://restart-cancelled', () => {
    if (saved) reopenPopouts();
    saved = false;
  });
}

async function confirmInstallUpdate() {
  if (_updateInstalling) return;
  _updateInstalling = true;

  const laterBtn = $('update-dialog-later');
  const installBtn = $('update-dialog-install');
  if (laterBtn) laterBtn.disabled = true;
  if (installBtn) {
    installBtn.disabled = true;
    installBtn.textContent = I18n.t('updater.installing');
  }
  syncUpdateSettingsUi();

  let saved = false;
  const stopInstalling = () => {
    if (saved && typeof reopenPopouts === 'function') reopenPopouts();
    window.__TAURI__?.event?.emit?.('app://restart-cancelled');
    _updateInstalling = false;
    if (laterBtn) laterBtn.disabled = false;
    if (installBtn) {
      installBtn.disabled = false;
      installBtn.textContent = I18n.t('updater.install_btn');
    }
    syncUpdateSettingsUi();
  };

  try {
    // The slow part first: what is typed meanwhile is saved below. This window
    // goes last, it is the one the user is in.
    await api.downloadUpdate();
    // The user keeps text that could not be saved: no install, nothing failed.
    saved = (await _otherWindowsSaved()) && (await _savedForRestart());
    if (!saved) return stopInstalling();
    await api.installUpdate();
  } catch (err) {
    stopInstalling();
    const message = (err && (err.message || err.code)) || String(err);
    if (typeof showToast === 'function') {
      showToast(I18n.t('updater.install_failed', { message }));
    }
  }
}

async function maybeAutoCheckForUpdate() {
  if (!_isMainTauriWindow()) return null;
  if (state.settings && state.settings.update_disabled) return null;

  try {
    const info = await api.checkForUpdate({ auto: true });
    if (info && info.version) {
      _pendingUpdate = info;
      _updateStatus = { kind: 'available', info };
      syncUpdateSettingsUi();
      showUpdateDialog(info);
      return info;
    }
    return null;
  } catch (err) {
    console.debug('[updater] auto-check failed:', err);
    return null;
  }
}

async function manualCheckForUpdate() {
  if (!window.__TAURI__) {
    _updateStatus = { kind: 'error', message: 'Unavailable' };
    syncUpdateSettingsUi();
    return null;
  }

  _updateStatus = { kind: 'checking' };
  syncUpdateSettingsUi();

  try {
    const info = await api.checkForUpdate({ auto: false });
    if (info && info.version) {
      _pendingUpdate = info;
      _updateStatus = { kind: 'available', info };
      syncUpdateSettingsUi();
      showUpdateDialog(info);
      return info;
    }
    _pendingUpdate = null;
    _updateStatus = { kind: 'up-to-date' };
    syncUpdateSettingsUi();
    return null;
  } catch (err) {
    const message = (err && (err.message || err.code)) || String(err);
    _updateStatus = { kind: 'error', message };
    syncUpdateSettingsUi();
    return null;
  }
}
