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

  try {
    // Installing restarts the app, which asks no window to save.
    if (typeof closePopouts === 'function' && !(await closePopouts())) throw { message: I18n.t('toast.popout_unsaved') };
    await api.installUpdate();
  } catch (err) {
    if (typeof reopenPopouts === 'function') reopenPopouts();
    _updateInstalling = false;
    if (laterBtn) laterBtn.disabled = false;
    if (installBtn) {
      installBtn.disabled = false;
      installBtn.textContent = I18n.t('updater.install_btn');
    }
    syncUpdateSettingsUi();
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
