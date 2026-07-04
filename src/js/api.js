/* ═══════════════════════════════════════════════════════
   JASPER UI — api.js
   Thin wrappers over every registered Tauri command.
   Loaded first (before data.js); exposes a single global `const api`.

   Design: Option A (ordered globals, no ES modules yet).
   All callers in this codebase reach commands through `api.*` so
   the invoke string is defined exactly once. Option B (convert to
   type=module imports) is deferred until the full command surface
   stabilises; converting mid-wiring multiplies merge risk.

   Error contract: every wrapper catches the structured VaultError
   the Rust side emits as `{ kind, message }` and rethrows a
   normalised `{ code, message }` object so callers and the error
   toast/dialog card have a stable shape regardless of which command
   failed.
   ═══════════════════════════════════════════════════════ */

'use strict';

// Normalise whatever Tauri surfaces for a rejected invoke into a stable
// { code, message } shape.  The Rust VaultError serialises as
// { code: "NoVault"|"NotFound"|..., message: "..." } via serde's internal tag.
function _normaliseError(err) {
  if (err && typeof err === 'object') {
    // Structured VaultError / SettingsError from Rust: { code, message }
    if (err.code) {
      return { code: err.code, message: err.message || String(err.code) };
    }
  }
  // Plain string or unknown shape
  return { code: 'Unknown', message: String(err) };
}

// ── Error routing ───────────────────────────────────────
// Map a normalised { code, message } error to a user-friendly string.
// Never include absolute filesystem paths in the returned text.
const ERROR_MESSAGES = {
  NoVault:      'No vault is open. Please open a vault first.',
  NotFound:     'File or folder not found.',
  AlreadyExists:'A file or folder with that name already exists.',
  OutsideVault: 'That path is outside the vault boundary.',
  InvalidPath:  'Invalid path.',
  Io:           'A storage error occurred. Check that the vault folder is accessible.',
  Json:         'Settings could not be read (invalid format).',
  NoConfigDir:  'App configuration directory is not available.',
  Unknown:      'An unexpected error occurred.',
};

// Transient errors surface as toasts; destructive / blocking ones as dialogs.
// This set defines which codes need a dialog instead of a toast.
const DIALOG_ERROR_CODES = new Set(['NoVault', 'OutsideVault', 'InvalidPath']);

// Route a caught error to the appropriate UI surface.
// Depends on showToast() (modals.js) and showErrorDialog() (modals.js),
// both of which are loaded after api.js in the global scope.
function _routeError(err) {
  const { code } = err;
  const msg = ERROR_MESSAGES[code] || ERROR_MESSAGES.Unknown;
  if (DIALOG_ERROR_CODES.has(code)) {
    // Blocking error: show a small dialog (not a toast that auto-dismisses).
    if (typeof showErrorDialog === 'function') showErrorDialog(msg);
    else if (typeof showToast === 'function') showToast(msg);
  } else {
    // Transient: toast is sufficient.
    if (typeof showToast === 'function') showToast(msg);
  }
}

// All invoke paths live here; callers never spell out a command string.
const api = {
  // ── Vault lifecycle ────────────────────────────────────
  // Open a vault by absolute path; returns Vec<FileNode>.
  // (Native folder-picker dialog is a follow-up: needs tauri-plugin-dialog.)
  setVault(path) {
    return window.__TAURI__.core.invoke('set_vault', { path })
      .catch(err => { throw _normaliseError(err); });
  },

  // Prompt the user to choose a vault folder via the native OS dialog, then
  // register and open it. Falls back to window.prompt when the Tauri dialog
  // plugin is unavailable (e.g. during headless Playwright tests, which inject
  // their own stub).
  async selectVault() {
    let path = null;
    const dialog = window.__TAURI__ && window.__TAURI__.dialog;
    if (dialog && typeof dialog.open === 'function') {
      path = await dialog.open({ directory: true, multiple: false });
    } else {
      path = window.prompt('Enter the path to your vault folder:');
    }
    if (!path || !String(path).trim()) return null;
    path = String(path).trim();

    // Register (dedups by canonical path) then open via the registry flow so
    // the vault is tracked in jasper.json and flagged open.
    const added = await this.addVault(path);
    return this.openVault(added.id);
  },

  // ── Vault registry (EH-0009) ──────────────────────────
  // Register a vault directory by absolute path. Dedups by canonical path.
  // Returns { id, path }. Does NOT open — call openVault(id) afterwards.
  addVault(path) {
    return window.__TAURI__.core.invoke('add_vault', { path })
      .catch(err => { throw _normaliseError(err); });
  },

  // Remove a vault from the registry by id. Returns true if removed, false if
  // absent or currently open (open vaults can't be removed).
  removeVault(id) {
    return window.__TAURI__.core.invoke('remove_vault', { id })
      .catch(err => { throw _normaliseError(err); });
  },

  // List all registered vaults: [{ id, path, ts, open }].
  listVaults() {
    return window.__TAURI__.core.invoke('list_vaults')
      .catch(err => { throw _normaliseError(err); });
  },

  // Open a vault by id (preferred) or path. Marks it open in the registry and
  // returns the flat file tree (Vec<FileNode>).
  openVault(idOrPath) {
    return window.__TAURI__.core.invoke('open_vault', { idOrPath })
      .catch(err => { throw _normaliseError(err); });
  },

  // Close the currently-open vault (marks it closed in the registry).
  closeVault() {
    return window.__TAURI__.core.invoke('close_vault')
      .catch(err => { throw _normaliseError(err); });
  },

  // Re-read the currently open vault's flat file tree; returns Vec<FileNode>.
  readVaultTree() {
    return window.__TAURI__.core.invoke('read_vault_tree')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── File I/O ───────────────────────────────────────────
  // Read a file's text contents by vault-relative path.
  readFile(rel) {
    return window.__TAURI__.core.invoke('read_file', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // File stat for a vault-relative path: { size, mtime_ms, ctime_ms }.
  // ctime_ms is creation/birth time (falls back to mtime_ms where birthtime is
  // unsupported); mtime_ms is the modification time; both are epoch ms.
  getFileStat(rel) {
    return window.__TAURI__.core.invoke('get_file_stat', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // Vault-wide filesystem info: { case_insensitive }. Probed once on vault
  // open; true on macOS/Windows (case-insensitive FS), false on Linux.
  getVaultFsInfo() {
    return window.__TAURI__.core.invoke('get_vault_fs_info')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── jasper-vault:// resource prefix (EH-0003) ──────────
  // Return the URL prefix the frontend prepends to vault-relative media paths
  // to build jasper-vault:// resource URLs: `jasper-vault://<token>/`. The token
  // is a per-session secret generated once at startup; requests whose first path
  // segment doesn't match it are rejected with 403 by the protocol handler.
  // Rejects with NoVault when no vault is open (the prefix is only meaningful
  // when a vault root can be resolved against).
  //
  // The getResourceUrl(relPath) helper + ![[embed]] translation lives in the
  // markdown pipeline (§8); here we expose only the raw prefix.
  getResourcePrefix() {
    return window.__TAURI__.core.invoke('get_resource_prefix')
      .catch(err => { throw _normaliseError(err); });
  },

  // Overwrite an *existing* file (use createNote for new files).
  writeFile(rel, contents) {
    return window.__TAURI__.core.invoke('write_file', { rel, contents })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Create ─────────────────────────────────────────────
  // Create a new note; errors if the path already exists. Returns FileNode.
  createNote(rel, contents = '') {
    return window.__TAURI__.core.invoke('create_note', { rel, contents })
      .catch(err => { throw _normaliseError(err); });
  },

  // Create a new folder (parent must already exist). Returns FileNode.
  createFolder(rel) {
    return window.__TAURI__.core.invoke('create_folder', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Rename / move ──────────────────────────────────────
  // Rename or move an entry within the vault.
  // When updateLinks is true (default), [[wikilinks]] across the vault that
  // pointed at the old name are rewritten to the new name.
  // Returns { old_rel, new_rel, links_rewritten }.
  renameEntry(from, to, updateLinks = true) {
    return window.__TAURI__.core.invoke('rename_entry', { from, to, updateLinks })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Backlinks (metadata cache, EH-0019) ────────────────
  // Returns BacklinkHit[] for the given file: every other file that links to
  // it. Each hit: { source_path, line_no, link_text, snippet }.
  getBacklinks(rel) {
    return window.__TAURI__.core.invoke('get_backlinks', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Graph edges (metadata cache, EH-0018) ──────────────
  // Returns every resolved link edge in the vault, flattened from the cache's
  // `resolved` map. The cache is the single source of truth shared with
  // backlinks and the reading view, so the graph never re-derives a link map.
  // Each edge: { source, target, weight }.
  getGraphEdges() {
    return window.__TAURI__.core.invoke('get_graph_edges')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── File metadata (metadata cache, properties panel) ───
  // Returns the parsed metadata for one file from the cache:
  //   { tags: string[], links: {link,display,line_no}[], frontmatter: Object|null, link_count: number }
  // Not-found / non-markdown files resolve to an empty view (not an error).
  getFileMetadata(rel) {
    return window.__TAURI__.core.invoke('get_file_metadata', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Delete ─────────────────────────────────────────────
  // mode: "trash" (moves to <vault>/.trash/) | "permanent" (irreversible).
  deleteEntry(rel, mode = 'trash') {
    return window.__TAURI__.core.invoke('delete_entry', { rel, mode })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Markdown rendering ─────────────────────────────────
  // Read `rel` from the vault and return sanitized HTML with resolved
  // [[wikilinks]] (rendered server-side by pulldown-cmark).
  renderMarkdown(rel) {
    return window.__TAURI__.core.invoke('render_markdown', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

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

  // ── Error surface helpers ──────────────────────────────
  // Route a caught VaultError/SettingsError to the appropriate UI surface
  // (toast for transient, dialog for blocking/destructive) and re-throw so
  // callers that need to recover can still catch it.
  handleError(err) {
    const normalised = _normaliseError(err);
    _routeError(normalised);
    return normalised; // return (not re-throw) so callers can decide
  },

  // ── Vault full-text search (EH-0010) ──────────────────
  // Returns up to 200 ranked SearchHit objects for the given query string.
  // Supports path:/file:/tag:/line:/section:/[property] operators.
  searchVault(query) {
    return window.__TAURI__.core.invoke('search_vault', { query })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Delete with optional confirmation gate ─────────────
  // Wraps deleteEntry behind the "Confirm before deleting files" setting.
  // When `confirmNeeded` is true (driven by state.settings.confirm_delete),
  // shows the confirm-delete dialog and resolves to false if the user cancels.
  // `mode` defaults to the persisted per-vault "Deleted files" preference
  // (state.vaultConfig.delete_mode), falling back to 'trash' for safety.
  // Resolves to true after a successful delete, rejects on error.
  async deleteEntryConfirmed(rel, mode = null, confirmNeeded = true) {
    const effectiveMode = mode || (state.vaultConfig && state.vaultConfig.delete_mode) || 'trash';
    if (confirmNeeded) {
      const confirmed = await showConfirmDeleteDialog(rel);
      if (!confirmed) return false;
    }
    await this.deleteEntry(rel, effectiveMode);
    return true;
  },
};
