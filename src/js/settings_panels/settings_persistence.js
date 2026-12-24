/* ═══════════════════════════════════════════════════════
   JASPER UI — settings_persistence.js
   Settings persistence helpers.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── Settings persist helpers ───────────────────────────
// Global settings (EH-0009): fire-and-forget write of state.settings.
// Skipped silently when called outside the Tauri runtime (headless tests).
// set_settings overwrites every global field, so a `{}` built after a failed
// getSettings would reset cli/locale/etc. Only persist once loaded from Rust.
function _persistSettings() {
  if (!state.settings || !state.settingsLoaded) return;
  api.setSettings(state.settings).catch(err => {
    console.warn('[settings] setSettings failed:', err);
  });
}

// Adopt global settings saved by any window (`app://settings-changed`, sent by
// Rust after set_settings/set_cli_enabled persist). set_settings overwrites
// every webview-writable field from the sender's copy, so a window that kept a
// stale state.settings would undo another window's change on its next save.
// Also re-applies what the boot path applies (theme, scheme, locale).
function _applyGlobalSettingsChange(next) {
  if (!next || typeof next !== 'object') return;
  const prevLocale = (state.settings && state.settings.locale) || 'auto';
  state.settings = next;
  state.settingsLoaded = true;
  if (typeof applyTheme === 'function') applyTheme();
  if (typeof applyColorScheme === 'function') applyColorScheme();
  const locale = next.locale || 'auto';
  if (locale !== prevLocale) {
    I18n.ensureLocale(locale).then(() => {
      if (((state.settings && state.settings.locale) || 'auto') !== locale) return;
      if (typeof translateDOMTree === 'function') translateDOMTree(document.body);
      if (state.settingsOpen && typeof _applySettingsToPanel === 'function') {
        _applySettingsToPanel();
      }
    });
  }
  // Date/time display prefs are global; the properties panel formats with them.
  if (typeof renderPropertiesPanel === 'function' && state.workspace) {
    try { renderPropertiesPanel(); } catch (_) { /* no active leaf */ }
  }
  if (state.settingsOpen && typeof _applySettingsToPanel === 'function') {
    _applySettingsToPanel();
  }
}

// Per-vault config (EH-0015 §2): debounced flush to .jasper/{appearance,app}.json.
// Mirrors Obsidian's renderer-side `requestSaveConfig` (1s trailing debounce):
// a burst of setVaultConfig() updates coalesces into a single disk write so
// dragging the font-size slider doesn't hammer the filesystem. Skipped silently
// outside the Tauri runtime (headless tests) or when no vault is open.
const VAULT_CONFIG_SAVE_DEBOUNCE_MS = 1000;
let _vaultConfigSaveTimer = null;
function _requestSaveVaultConfig() {
  if (!window.__TAURI__) return;
  clearTimeout(_vaultConfigSaveTimer);
  _vaultConfigSaveTimer = setTimeout(_flushVaultConfigToBackend, VAULT_CONFIG_SAVE_DEBOUNCE_MS);
}

// Returns the save promise so quit/vault-switch callers can await it.
function _flushVaultConfigToBackend() {
  return api.saveVaultConfig().catch(err => {
    console.warn('[vaultConfig] saveVaultConfig failed:', err);
  });
}

// Immediately flush any pending debounced vault-config save against the
// CURRENTLY active vault, cancelling the timer. Call this before switching to
// a different vault (e.g. `cli://open-vault`) — otherwise a pending
// appearance/delete-mode change made in the outgoing vault's debounce window
// fires only after the switch, when Rust's active_vault_config already
// points at the new vault, silently losing the change (or misdirecting the
// save at the wrong vault). Mirrors flushHotkeysNow()/flushWorkspaceNow().
function flushVaultConfigNow() {
  if (!window.__TAURI__) return Promise.resolve();
  if (_vaultConfigSaveTimer === null) return Promise.resolve();
  clearTimeout(_vaultConfigSaveTimer);
  _vaultConfigSaveTimer = null;
  return _flushVaultConfigToBackend();
}

// Update one per-vault config key in Rust memory (immediate UI consistency) and
// schedule a debounced flush. No-op outside the Tauri runtime or with no vault.
function _setVaultConfigKey(key, value) {
  if (!window.__TAURI__ || !state.vaultConfig) return;
  state.vaultConfig[key] = value;
  api.setVaultConfig(key, value).catch(err => {
    console.warn('[vaultConfig] setVaultConfig failed:', err);
  });
  _requestSaveVaultConfig();
  // Minimal Theme Settings follows readable line length and line numbers.
  window.__pluginApp?.vault?.trigger?.('config-changed', key);
}

// Fetch the newly-open vault's per-vault config and apply its appearance
// immediately. Shared by every vault-open path (auto-open on startup, the
// "Open vault" placeholder button) so none of them forget it — without this,
// state.vaultConfig stays null and every appearance/delete-mode change from
// that session silently fails to persist (`_setVaultConfigKey` no-ops on a
// null vaultConfig). Safe outside Tauri / on failure: leaves the stylesheet
// defaults in place.
async function _loadAndApplyVaultConfig() {
  if (!window.__TAURI__) return;
  try {
    const cfg = await api.getVaultConfig();
    state.vaultConfig = cfg;
    applySettingsToDom(cfg);
  } catch (err) {
    console.warn('[vaultConfig] getVaultConfig failed:', err);
  }
  if (typeof syncVaultWatchState === 'function') await syncVaultWatchState();
  // Load the per-vault hotkey registry (EH-0016) alongside the config so every
  // vault-open path picks up its keybindings. Non-fatal on failure: defaults
  // stay in place.
  await loadHotkeys();
  // Load the per-vault workspace split-tree (EH-0013) the same way, then
  // re-render so a saved multi-pane layout appears immediately on open.
  // loadWorkspace/requestSaveWorkspace/flushWorkspaceNow live in
  // workspace_persistence.js (loaded before this file) so every fixture that
  // loads it to exercise openFileInEditor/closeActiveTab/setLeftPanel has them.
  await loadWorkspace();
  renderWorkspaceTree();
}
