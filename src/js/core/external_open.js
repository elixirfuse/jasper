/* ═══════════════════════════════════════════════════════
   JASPER UI — external_open.js
   "Open file from outside the vault…" + OS file associations (Obsidian 1.14
   parity). The backend (commands/external_open.rs) validates the path and,
   when the file is outside every registered vault, registers its parent
   folder as a TEMPORARY vault. It answers with the same cli://open-vault /
   cli://open-file events the CLI uses, so opening goes through the normal
   vault-switch path (_dispatchCliEvent in listeners.js: flush, teardown,
   open_vault, plugins) instead of any special read path.
   Loaded after listeners.js (uses _dispatchCliEvent) and before main.js.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Mirror of OPENABLE_EXTENSIONS (src-tauri/src/external_open.rs) and
// bundle.fileAssociations (tauri.conf.json). The backend re-validates.
const EXTERNAL_OPEN_EXTENSIONS = ['md', 'markdown', 'base', 'canvas'];

// Replay a backend-produced [[name, jsonPayloadString], ...] list through the
// shared CLI dispatcher, in order (open-vault must finish before open-file).
async function _dispatchExternalOpenEvents(events) {
  for (const pair of events || []) {
    if (!Array.isArray(pair) || pair.length < 2) continue;
    const [name, payload] = pair;
    let parsed;
    try { parsed = typeof payload === 'string' ? JSON.parse(payload) : payload; } catch (_) { parsed = payload; }
    await _dispatchCliEvent(name, parsed);
    // _handleCliOpenVault only sets activeVaultId on success (and toasts the
    // failure). Stop rather than open a same-named file in the OLD vault.
    if (name === 'cli://open-vault' && state.activeVaultId !== parsed) return;
  }
}

function _externalOpenFailed(err) {
  const detail = err && (err.message || err.code) ? `: ${err.message || err.code}` : '';
  showToast(`${I18n.t('external.open_failed')}${detail}`);
}

// Open one absolute path (picker result or test input). Returns true when the
// backend accepted it and its events were dispatched.
async function openExternalPath(path) {
  if (!path || !String(path).trim()) return false;
  try {
    const events = await api.openExternalFile(String(path).trim());
    await _dispatchExternalOpenEvents(events);
    return true;
  } catch (err) {
    _externalOpenFailed(err);
    return false;
  }
}

// Command palette / vault manager entry point: native file picker, then open.
async function openExternalFileFromPicker() {
  let path = null;
  try {
    path = await api.pickExternalFile(EXTERNAL_OPEN_EXTENSIONS, I18n.t('external.filter_name'));
  } catch (err) {
    _externalOpenFailed(err);
    return false;
  }
  if (!path) return false; // cancelled
  const ok = await openExternalPath(path);
  if (ok && typeof closeVaultManager === 'function' && state.activeVaultId) {
    // Picked from the vault manager (e.g. the starter window): dismiss it.
    try { closeVaultManager(true); } catch (_) { /* not open */ }
  }
  return ok;
}

function _currentWindowLabel() {
  const w = window.__TAURI__ && window.__TAURI__.window;
  try { return w && typeof w.getCurrentWindow === 'function' ? w.getCurrentWindow().label : null; } catch (_) { return null; }
}

// OS-originated opens arriving while this window is already running. JS
// event.listen is target-Any (every window hears every emit), so the payload
// names its target window and the others ignore it.
function registerExternalOpenListener() {
  const eventApi = window.__TAURI__ && window.__TAURI__.event;
  if (!eventApi) return;
  const forMe = p => p && (!p.target || p.target === _currentWindowLabel());
  eventApi.listen('app://open-external', (event) => {
    const p = event && event.payload;
    if (forMe(p)) _dispatchExternalOpenEvents(p.events);
  });
  eventApi.listen('app://open-external-failed', (event) => {
    const p = event && event.payload;
    if (!forMe(p)) return;
    const first = Array.isArray(p.errors) && p.errors.length ? p.errors[0] : '';
    _externalOpenFailed(first ? { message: first } : null);
  });
}
