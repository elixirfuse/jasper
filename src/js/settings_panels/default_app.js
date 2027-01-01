/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_panels/default_app.js
   Settings > General > Default app: which of Jasper's file types the system
   opens with Jasper, and the button that asks for the rest. The types and the
   app are fixed in Rust (default_app.rs); nothing here names one.
   ═══════════════════════════════════════════════════════ */

'use strict';

// The button waits for the system's own questions (macOS), so a status read
// that finishes meanwhile must not give it back.
let _defaultAppBusy = false;

function _renderDefaultApp(status) {
  const btn = $('setting-default-app');
  if (!btn) return; // another panel is shown
  const stateText = { true: 'yes', false: 'no', null: 'unknown' };
  $('setting-default-app-status').textContent = status.kinds
    .map(kind => I18n.t(`settings.general.default_app_${stateText[kind.is_default]}`, {
      type: I18n.t(`settings.general.default_app_${kind.id}`),
    }))
    .join(' · ');
  const allOurs = status.kinds.every(kind => kind.is_default === true);
  const hint = {
    system_settings: allOurs ? '' : 'settings.general.default_app_windows',
    move_app: 'settings.general.default_app_move',
    not_installed: 'settings.general.default_app_not_installed',
  }[status.method];
  $('setting-default-app-hint').textContent = hint ? I18n.t(hint) : '';
  btn.disabled = _defaultAppBusy || allOurs
    || status.method === 'move_app' || status.method === 'not_installed';
}

function syncDefaultAppRow() {
  if (!$('setting-default-app') || !window.__TAURI__) return Promise.resolve();
  return api.getDefaultAppStatus().then(_renderDefaultApp)
    .catch(err => console.warn('[settings] getDefaultAppStatus failed:', err));
}

async function makeJasperDefault() {
  if (_defaultAppBusy) return;
  _defaultAppBusy = true;
  $('setting-default-app').disabled = true;
  let status = null;
  try {
    status = await api.makeDefaultApp();
  } catch (err) {
    showToast(I18n.t('settings.general.default_app_failed', { message: err.message || err.code || err }));
  }
  _defaultAppBusy = false;
  if (!status) return syncDefaultAppRow();
  _renderDefaultApp(status);
  if (status.method === 'system_settings') {
    // The user changes it over there: read it again when they come back.
    window.addEventListener('focus', syncDefaultAppRow, { once: true });
  } else if (status.method === 'direct') {
    // Keeping another app is an answer, not a failure.
    const done = status.kinds.every(kind => kind.is_default === true);
    showToast(I18n.t(`settings.general.default_app_${done ? 'done' : 'kept'}`));
  }
}
