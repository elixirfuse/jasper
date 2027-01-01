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

  // ── Community plugin catalog (plugin_catalog.rs) ─────
  // Rust does every network fetch (GitHub hosts only); the webview CSP stays
  // closed to remote origins.
  pluginCatalogList() {
    return window.__TAURI__.core.invoke('plugin_catalog_list')
      .catch(err => { throw _normaliseError(err); });
  },
  pluginCatalogInstall(id, repo) {
    return window.__TAURI__.core.invoke('plugin_catalog_install', { id, repo })
      .catch(err => { throw _normaliseError(err); });
  },
  pluginCatalogCheckUpdates() {
    return window.__TAURI__.core.invoke('plugin_catalog_check_updates')
      .catch(err => { throw _normaliseError(err); });
  },
  // Installed plugins Obsidian deprecated (this version) or removed.
  pluginCatalogFlagged() {
    return window.__TAURI__.core.invoke('plugin_catalog_flagged')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Keychain (Settings > Keychain) ───────────────────
  // Secrets live in the OS credential store. Write-only by design: there is
  // no get, so the webview (and plugins in it) can never read a value back.
  // Plugin secrets (pluginSecretsLoad) are the one scoped exception.
  keychainList() {
    return window.__TAURI__.core.invoke('keychain_list')
      .catch(err => { throw _normaliseError(err); });
  },
  // Chained on one key with the plugin-secret writes below: every write
  // rewrites the shared name index (keychain.json), so two in flight at once
  // could drop a name.
  keychainSet(name, value) {
    return _serialWrite('keychain.json', () => window.__TAURI__.core.invoke('keychain_set', { name, value }))
      .catch(err => { throw _normaliseError(err); });
  },
  keychainDelete(name) {
    return _serialWrite('keychain.json', () => window.__TAURI__.core.invoke('keychain_delete', { name }))
      .catch(err => { throw _normaliseError(err); });
  },
  // Obsidian's app.secretStorage (obsidian/app.js). The one read of stored
  // values: Rust scopes it to this window's vault and the
  // `plugin-secret.<vault id>.` names (keychain/plugin_secrets.rs).
  pluginSecretsLoad() {
    return window.__TAURI__.core.invoke('plugin_secrets_load')
      .catch(err => { throw _normaliseError(err); });
  },
  // `value === ''` deletes the secret.
  pluginSecretSet(id, value) {
    return _serialWrite('keychain.json', () => window.__TAURI__.core.invoke('plugin_secret_set', { id, value }))
      .catch(err => { throw _normaliseError(err); });
  },

  // Check whether a newer signed release is available (EH-0010).
  // `opts.auto` indicates an automatic startup check (skipped by Rust when
  // `update_disabled` is true). Returns UpdateInfo | null.
  checkForUpdate(opts) {
    return window.__TAURI__.core.invoke('check_for_update', {
      autoCheck: !!(opts && opts.auto),
    }).catch(err => { throw _normaliseError(err); });
  },

  // Download and verify the update found by checkForUpdate (main window only).
  downloadUpdate() {
    return window.__TAURI__.core.invoke('download_update')
      .catch(err => { throw _normaliseError(err); });
  },

  // Install the downloaded update and restart Jasper. Asks no window to save:
  // confirmInstallUpdate does that first.
  installUpdate() {
    return window.__TAURI__.core.invoke('install_update')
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
  getAutostart() {
    return window.__TAURI__.core.invoke('get_autostart')
      .catch(err => { throw _normaliseError(err); });
  },

  setAutostart(enabled) {
    return window.__TAURI__.core.invoke('set_autostart', { enabled })
      .catch(err => { throw _normaliseError(err); });
  },

  registerCli() {
    return window.__TAURI__.core.invoke('register_cli')
      .catch(err => { throw _normaliseError(err); });
  },

  // Settings > General > Default app. Both resolve to
  // { method, kinds: [{ id, is_default }] }, read from the system.
  getDefaultAppStatus() {
    return window.__TAURI__.core.invoke('get_default_app_status')
      .catch(err => { throw _normaliseError(err); });
  },

  makeDefaultApp() {
    return window.__TAURI__.core.invoke('make_default_app')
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

  // List every font family installed on the host OS (EH-0005 / TODO.md §16),
  // deduped and sorted. Backs the Appearance settings font-family dropdown.
  // No vault needs to be open.
  listSystemFonts() {
    return window.__TAURI__.core.invoke('list_system_fonts')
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

  // ── Per-vault frontmatter property-type registry (EH-0006/EH-0015) ───
  // Return the active vault's `.jasper/types.json` map (property name ->
  // widget-type string, e.g. { "Author": "text" }). Empty map if never
  // saved. Rejects with NoVault when no vault is open.
  getTypesConfig() {
    return window.__TAURI__.core.invoke('load_types_config')
      .catch(err => { throw _normaliseError(err); });
  },

  // Replace the in-memory types registry IN MEMORY (immediate UI
  // consistency); pair with a debounced saveTypesConfig() to flush to disk.
  // `map` is the full property->widget-type map.
  setTypesConfig(map) {
    return window.__TAURI__.core.invoke('set_types_config', { map })
      .catch(err => { throw _normaliseError(err); });
  },

  // Flush the active types registry to .jasper/types.json. The frontend
  // debounces this (1s) on the JS side; call after a burst of
  // setTypesConfig updates.
  saveTypesConfig() {
    return window.__TAURI__.core.invoke('save_types_config')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Plugin enable-state persistence (TODO.md §11) ────
  // Return the active vault's core plugin states (id -> enabled bool).
  // Defaults are injected for any missing keys. Rejects with NoVault when
  // no vault is open.
  getCorePlugins() {
    return window.__TAURI__.core.invoke('get_core_plugins')
      .catch(err => { throw _normaliseError(err); });
  },

  // Persist the full core plugin enable-state map to
  // .jasper/core-plugins.json.
  setCorePlugins(states) {
    return _serialWrite('.jasper/core-plugins.json', () => window.__TAURI__.core.invoke('set_core_plugins', { states }))
      .catch(err => { throw _normaliseError(err); });
  },

  // Restricted mode belongs to the device. Never read it from vaultConfig.
  getRestrictedMode() {
    return window.__TAURI__.core.invoke('get_restricted_mode')
      .catch(err => { throw _normaliseError(err); });
  },

  setRestrictedMode(vaultId, restricted) {
    return window.__TAURI__.core.invoke('set_restricted_mode', { vaultId, restricted })
      .catch(err => { throw _normaliseError(err); });
  },

  // Return the active vault's community plugin enabled ids (a string
  // array). Rejects with NoVault when no vault is open.
  getCommunityPlugins() {
    return window.__TAURI__.core.invoke('get_community_plugins')
      .catch(err => { throw _normaliseError(err); });
  },

  // Persist the community plugin enabled-ids list to
  // .jasper/community-plugins.json.
  setCommunityPlugins(ids) {
    return _serialWrite('.jasper/community-plugins.json', () => window.__TAURI__.core.invoke('set_community_plugins', { ids }))
      .catch(err => { throw _normaliseError(err); });
  },

  // Scan <vaultRoot>/.jasper/plugins/*/manifest.json and return every
  // well-formed plugin manifest ({ id, dir, name, version, ... }). Backs the
  // boot loader's enabled-set resolution in _bootPlugins(). The Rust command
  // takes no args (vault root comes from AppState); rejects with NoVault when
  // no vault is open.
  listPlugins() {
    return window.__TAURI__.core.invoke('list_plugins')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Per-device plugin consent (EH-0003 consent gate) ──
  // Whether `pluginId` is per-device trusted for `vaultId`. The trust store
  // lives in the global jasper.json (per-device, NOT synced), so a synced
  // .jasper/community-plugins.json enable-state alone cannot trigger a load.
  // _bootPlugins (main.js) checks this before evaluating a community plugin's
  // main.js. Returns false when untrusted (default-deny).
  isPluginTrusted(vaultId, pluginId) {
    return window.__TAURI__.core.invoke('is_plugin_trusted', { vaultId, pluginId })
      .catch(err => { throw _normaliseError(err); });
  },

  // 'trusted' | 'untrusted' | 'changed' ('changed' = trusted, but main.js or the
  // declared permissions no longer match the pin, e.g. a sync pulled an update).
  pluginTrustStatus(vaultId, pluginId) {
    return window.__TAURI__.core.invoke('plugin_trust_status', { vaultId, pluginId })
      .catch(err => { throw _normaliseError(err); });
  },

  // Per-plugin { trust_status, main_hash, compat } map for every installed
  // plugin in the open vault.
  listPluginStatuses() {
    return window.__TAURI__.core.invoke('list_plugin_statuses')
      .catch(err => { throw _normaliseError(err); });
  },

  // Ask the user (native dialog, worded in Rust) to trust `pluginId` under
  // `vaultId`. Resolves true when trusted, false when they declined. No dialog
  // when this exact main.js is already trusted. Rejects unless `expectedHash`
  // is the live main.js hash.
  trustPlugin(vaultId, pluginId, expectedHash) {
    return window.__TAURI__.core.invoke('trust_plugin', {
      vaultId,
      pluginId,
      expectedHash: expectedHash || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  // Revoke per-device trust and pinned hash for `pluginId` under `vaultId`.
  revokePluginTrust(vaultId, pluginId) {
    return window.__TAURI__.core.invoke('revoke_plugin_trust', { vaultId, pluginId })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── What plugins may connect to (plugin_net.rs) ──
  // { ask_new_hosts, truncated, connections: [{ plugin, address, requests,
  //   refused, local, state }] } for the open vault.
  pluginConnections() {
    return window.__TAURI__.core.invoke('plugin_connections')
      .catch(err => { throw _normaliseError(err); });
  },
  blockPluginHost(address) {
    return window.__TAURI__.core.invoke('plugin_block_host', { address })
      .catch(err => { throw _normaliseError(err); });
  },
  // Native question. Resolves false when the user keeps the block.
  unblockPluginHost(address) {
    return window.__TAURI__.core.invoke('plugin_unblock_host', { address })
      .catch(err => { throw _normaliseError(err); });
  },
  revokePluginConnection(pluginId, address) {
    return window.__TAURI__.core.invoke('plugin_revoke_connection', { pluginId, address })
      .catch(err => { throw _normaliseError(err); });
  },
  // Turning it off raises a native question. Resolves the setting in force.
  setPluginAskNewHosts(ask) {
    return window.__TAURI__.core.invoke('plugin_set_ask_new_hosts', { ask })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Programs plugins may run (plugin_exec.rs) ──
  pluginExecStatus() {
    return window.__TAURI__.core.invoke('plugin_exec_status')
      .catch(err => { throw _normaliseError(err); });
  },
  killPluginExec(procId) {
    return window.__TAURI__.core.invoke('plugin_exec_kill', { procId })
      .catch(err => { throw _normaliseError(err); });
  },
  stopPluginExec(pluginId) {
    return window.__TAURI__.core.invoke('plugin_exec_stop_plugin', { pluginId })
      .catch(err => { throw _normaliseError(err); });
  },
  revokePluginExec(pluginId, programPath) {
    return window.__TAURI__.core.invoke('plugin_exec_revoke', { pluginId, programPath })
      .catch(err => { throw _normaliseError(err); });
  },

  // Delete an installed community plugin's folder under
  // <vaultRoot>/.jasper/plugins/<id>/`. Idempotent — a missing folder is a
  // no-op. The caller drops the id from the enabled list separately.
  uninstallPlugin(id) {
    return window.__TAURI__.core.invoke('uninstall_plugin', { pluginId: id })
      .catch(err => { throw _normaliseError(err); });
  },

  // Install a community plugin from a user-chosen local folder. Copies the
  // folder (validated by a manifest.json) into <vaultRoot>/.jasper/plugins/
  // and returns the parsed manifest ({ id, dir, name, version, ... }).
  installPlugin(folderPath) {
    return window.__TAURI__.core.invoke('install_plugin', { folderPath })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Community themes (theme system Phase C) ───────────
  // Scan <vaultRoot>/.jasper/themes/*/manifest.json and return every
  // well-formed theme manifest ({ name, dir, version, minAppVersion, author }).
  // Malformed / name≠folder themes are skipped by the backend. Rejects with
  // NoVault when no vault is open.
  // CSS snippets (.jasper/snippets/*.css). readCssSnippet is refused by the
  // backend unless the snippet is enabled AND trusted on this device.
  listCssSnippets() {
    return window.__TAURI__.core.invoke('list_css_snippets')
      .catch(err => { throw _normaliseError(err); });
  },
  readCssSnippet(name) {
    return window.__TAURI__.core.invoke('read_css_snippet', { name })
      .catch(err => { throw _normaliseError(err); });
  },
  setCssSnippetEnabled(name, enabled) {
    return _serialWrite('.jasper/snippets.json', () => window.__TAURI__.core.invoke('set_css_snippet_enabled', { name, enabled }))
      .catch(err => { throw _normaliseError(err); });
  },
  openSnippetsFolder() {
    return window.__TAURI__.core.invoke('open_snippets_folder')
      .catch(err => { throw _normaliseError(err); });
  },

  listThemes() {
    return window.__TAURI__.core.invoke('list_themes')
      .catch(err => { throw _normaliseError(err); });
  },

  // Read a community theme's theme.css. `dir` is the absolute theme folder
  // (from listThemes). The backend size-caps the read and REJECTS the whole
  // file if it references a remote resource (@import / off-origin url()) —
  // defense in depth over the CSP. Rejects with InvalidPath in that case.
  readThemeCss(dir) {
    return window.__TAURI__.core.invoke('read_theme_css', { dir })
      .catch(err => { throw _normaliseError(err); });
  },

  // Record per-device trust for a community theme's current theme.css SHA-256.
  trustTheme(dir) {
    return window.__TAURI__.core.invoke('trust_theme', { dir })
      .catch(err => { throw _normaliseError(err); });
  },

  // Open <vaultRoot>/.jasper/themes/ in the OS file manager (Manage button).
  // Creates the folder if absent. Rejects with NoVault when no vault is open.
  openThemesFolder() {
    return window.__TAURI__.core.invoke('open_themes_folder')
      .catch(err => { throw _normaliseError(err); });
  },
});
