/* ═══════════════════════════════════════════════════════
   JASPER UI — api_settings.js
   Tauri command wrappers for settings, config, and layout persistence.
   ═══════════════════════════════════════════════════════ */

'use strict';

Object.assign(api, {
  // ── Settings persistence (EH-0009) ─────────────────────
  // Return persisted settings (or Rust defaults if settings.json is absent).
  getSettings() {
    return window.__TAURI__.core.invoke('get_settings')
      .catch(err => { throw _normaliseError(err); });
  },

  // Persist a settings object to disk.
  // `settings` must match the Rust Settings shape:
  //   { vault_path: string, insider: boolean, update_disabled: boolean, disable_gpu: boolean, frame: 'native'|'custom', cli: boolean }
  setSettings(settings) {
    return window.__TAURI__.core.invoke('set_settings', { settings })
      .catch(err => { throw _normaliseError(err); });
  },

  // Toggle just the CLI flag (EH-0006) and spawn/stop the socket daemon to
  // match. Cheaper than setSettings when only the CLI toggle changed.
  setCliEnabled(enabled) {
    return window.__TAURI__.core.invoke('set_cli_enabled', { enabled })
      .catch(err => { throw _normaliseError(err); });
  },

  // Install a `jasper` launcher on the user's PATH (EH-0006 register-cli).
  // Resolves to the installed symlink/PATH entry on success.
  registerCli() {
    return window.__TAURI__.core.invoke('register_cli')
      .catch(err => { throw _normaliseError(err); });
  },

  // Drain any CLI events resolved from this process's own cold-start argv
  // (a `jasper file=...` invocation that launched the app, before any
  // frontend listener could exist to receive a live `cli://...` event).
  // Returns [[name, jsonPayloadString], ...] — same shape a live event
  // carries, just not yet JSON-parsed. Empty array if there was nothing
  // pending. Safe to call every startup: a no-op once drained.
  takePendingCliEvents() {
    return window.__TAURI__.core.invoke('take_pending_cli_events')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Per-vault config (EH-0015 §2) ─────────────────────
  // Return the active vault's merged config (appearance + app, app winning).
  // Shape: { accent_color: string, font_size: number, delete_mode: string, ... }.
  // Rejects with NoVault when no vault is open.
  getVaultConfig() {
    return window.__TAURI__.core.invoke('get_vault_config')
      .catch(err => { throw _normaliseError(err); });
  },

  // Update one key in the active vault config IN MEMORY (immediate UI
  // consistency); pair with a debounced saveVaultConfig() to flush to disk.
  // `value` may be any JSON value (string/number/boolean/object).
  setVaultConfig(key, value) {
    return window.__TAURI__.core.invoke('set_vault_config', { key, value })
      .catch(err => { throw _normaliseError(err); });
  },

  // Flush the active vault config to .jasper/{appearance,app}.json. The
  // frontend debounces this (1s) on the JS side; call after a burst of
  // setVaultConfig updates.
  saveVaultConfig() {
    return window.__TAURI__.core.invoke('save_vault_config')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Per-vault hotkeys (EH-0016) ───────────────────────
  // Return the active vault's merged hotkey map (defaults + overrides, overrides
  // winning). Shape: { commandId: [chord, ...] }. Rejects with NoVault when no
  // vault is open.
  getHotkeys() {
    return window.__TAURI__.core.invoke('get_hotkeys')
      .catch(err => { throw _normaliseError(err); });
  },

  // Factory-default hotkey map (no vault required). Fetched once at startup so
  // the JS side doesn't hand-maintain a parallel default table. Shape:
  // { commandId: [chord, ...] } with lowercase chords (matching/display are
  // case-insensitive, so this is display-safe).
  getDefaultHotkeys() {
    return window.__TAURI__.core.invoke('get_default_hotkeys')
      .catch(err => { throw _normaliseError(err); });
  },

  // Replace the in-memory hotkey map (immediate UI consistency); pair with a
  // debounced saveHotkeys() to flush to disk. `map` is the full effective map.
  setHotkeys(map) {
    return window.__TAURI__.core.invoke('set_hotkeys', { map })
      .catch(err => { throw _normaliseError(err); });
  },

  // Flush the active hotkey map to .jasper/hotkeys.json (overrides-only). The
  // frontend debounces this (1s) on the JS side; call after a burst of
  // setHotkeys updates (e.g. several rebinds in the settings panel).
  saveHotkeys() {
    return window.__TAURI__.core.invoke('save_hotkeys')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Per-vault workspace layout (EH-0013) ──────────────
  // Return the active vault's workspace split-tree. Rejects with NoVault when
  // no vault is open.
  getWorkspace() {
    return window.__TAURI__.core.invoke('get_workspace')
      .catch(err => { throw _normaliseError(err); });
  },

  // Replace the in-memory workspace tree (immediate UI consistency); pair
  // with a debounced saveWorkspace() to flush to disk. `tree` is the full
  // serialized split-tree document.
  setWorkspace(tree) {
    return window.__TAURI__.core.invoke('set_workspace', { tree })
      .catch(err => { throw _normaliseError(err); });
  },

  // Flush the active workspace tree to .jasper/workspace.json. The frontend
  // debounces this (1s) on the JS side; call after a burst of setWorkspace
  // updates (splits, resizes, tab moves).
  saveWorkspace() {
    return window.__TAURI__.core.invoke('save_workspace')
      .catch(err => { throw _normaliseError(err); });
  },
});
