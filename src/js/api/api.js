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

// Cache of the per-session `jasper-vault://<token>/` resource prefix (§3).
// Populated on first getResourcePrefix() call; null means "not yet fetched"
// (or the fetch returned nothing usable). Module-scope is correct: the token
// is per-app-session, generated at startup, so it never changes for the life
// of the page — re-fetching per embed would be needless churn.
// Attached to the global api object so api_io.js can also access and update it.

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
// Keys are resolved per call, not at load: I18n.init() runs after this file is
// parsed, so a load-time lookup would freeze the wrong locale.
const ERROR_MESSAGE_KEYS = {
  NoVault:       'error.no_vault',
  NotFound:      'error.not_found',
  AlreadyExists: 'error.already_exists',
  OutsideVault:  'error.outside_vault',
  InvalidPath:   'error.invalid_path',
  Io:            'error.io',
  Json:          'error.settings_unreadable',
  NoConfigDir:   'error.no_config_dir',
  Unknown:       'error.unknown',
};

function _errorMessage(code) {
  const key = ERROR_MESSAGE_KEYS[code] || ERROR_MESSAGE_KEYS.Unknown;
  return typeof I18n !== 'undefined' ? I18n.t(key) : key;
}

// Transient errors surface as toasts; destructive / blocking ones as dialogs.
// This set defines which codes need a dialog instead of a toast.
const DIALOG_ERROR_CODES = new Set(['NoVault', 'OutsideVault', 'InvalidPath']);

// Route a caught error to the appropriate UI surface.
// Depends on showToast() (modals_common.js) and showErrorDialog() (modals_common.js),
// both of which are loaded after api.js in the global scope.
function _routeError(err) {
  const { code } = err;
  const msg = _errorMessage(code);
  if (DIALOG_ERROR_CODES.has(code)) {
    // Blocking error: show a small dialog (not a toast that auto-dismisses).
    if (typeof showErrorDialog === 'function') showErrorDialog(msg);
    else if (typeof showToast === 'function') showToast(msg);
  } else {
    // Transient: toast is sufficient.
    if (typeof showToast === 'function') showToast(msg);
  }
}

// One write in flight per key (a vault-relative path). Write commands run off
// the main thread, so two invokes for the same file race to the backend's
// mutation queue: an older autosave could land after a newer one and win.
// Only the sender knows the order (the backend parses an async command's
// arguments on its runtime), so chain them here. Used for note writes and for
// every `.jasper/*` setter that sends the full new state or a delta
// (bookmarks, plugin enable lists, plugin data, snippets, publish config).
const _writeChains = new Map();
function _serialWrite(key, run) {
  const prev = _writeChains.get(key) || Promise.resolve();
  const next = prev.catch(() => {}).then(run);
  _writeChains.set(key, next);
  const done = () => { if (_writeChains.get(key) === next) _writeChains.delete(key); };
  next.then(done, done);
  return next;
}

// All invoke paths live here; callers never spell out a command string.
const api = {
  _resourcePrefixCache: null,
  // Resolves once every chained write already issued has settled. The write
  // commands resolve the vault root when they run, off the main thread, so a
  // write still in flight when the window switches vaults would land in the
  // NEW vault. The vault switch waits on this before it opens the next vault.
  waitForPendingWrites() {
    return Promise.all([..._writeChains.values()].map(p => p.catch(() => {})));
  },

  // ── Vault lifecycle ────────────────────────────────────
  // Open a vault by absolute path; returns Vec<FileNode>.
  // (Native folder-picker dialog is a follow-up: needs tauri-plugin-dialog.)
  setVault(path) {
    this._resourcePrefixCache = null; // token rotates on vault change (see getResourcePrefix)
    return window.__TAURI__.core.invoke('set_vault', { path })
      .catch(err => { throw _normaliseError(err); });
  },

  // Prompt the user to choose a vault folder via the native OS dialog, then
  // register and open it. Falls back to window.prompt when the Tauri dialog
  // plugin is unavailable (e.g. during headless Playwright tests, which inject
  // their own stub).
  // opts.beforeOpen: awaited after a folder is picked, before the backend
  // switches this window's vault (flush the outgoing vault's saves there);
  // resolving false cancels.
  async selectVault(opts) {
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
    // beforeOpen resolving false cancels, like dismissing the picker.
    if (opts && typeof opts.beforeOpen === 'function' && (await opts.beforeOpen()) === false) return null;
    return this.openVault(added.id);
  },

  // Native picker for a single note-like file ("Open file from outside the
  // vault…"). Same dialog plugin as pickFolder (dialog:default capability).
  // Falls back to window.prompt outside Tauri (headless tests stub this).
  async pickExternalFile(extensions, filterName) {
    const dialog = window.__TAURI__ && window.__TAURI__.dialog;
    let p = null;
    if (dialog && typeof dialog.open === 'function') {
      p = await dialog.open({
        directory: false,
        multiple: false,
        filters: [{ name: filterName || 'Markdown', extensions: extensions || [] }],
      });
    } else {
      p = window.prompt('Enter the path to a Markdown file:');
    }
    return p && String(p).trim() ? String(p).trim() : null;
  },

  // Validate an absolute file path and resolve where it opens (its registered
  // vault, or its parent folder as a temporary vault). Returns the
  // [[eventName, jsonPayload], ...] list to replay via _dispatchCliEvent.
  openExternalFile(path) {
    return window.__TAURI__.core.invoke('open_external_file', { path })
      .catch(err => { throw _normaliseError(err); });
  },

  // Parse + validate an in-app jasper:// / obsidian:// link click. Returns the
  // same [[eventName, jsonPayload], ...] list shape as openExternalFile.
  handleDeepLink(url) {
    return window.__TAURI__.core.invoke('handle_deep_link', { url })
      .catch(err => { throw _normaliseError(err); });
  },

  // Native OS confirmation dialog before a jasper:// deep link writes a note.
  confirmDeepLinkWrite(path, mode) {
    return window.__TAURI__.core.invoke('confirm_deep_link_write', { path, mode })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Vault registry (EH-0009) ──────────────────────────
  // Register a vault directory by absolute path. Dedups by canonical path.
  // Returns { id, path }. Does NOT open — call openVault(id) afterwards.
  addVault(path) {
    return window.__TAURI__.core.invoke('add_vault', { path })
      .catch(err => { throw _normaliseError(err); });
  },

  // Create a brand-new vault: mkdir `name` under `parent`, seed Welcome.md,
  // register and open it. Returns the flat file tree (Vec<FileNode>), same
  // shape as openVault. Rejects a duplicate name (AlreadyExists) or an invalid
  // name (InvalidPath).
  // Optional `copyFrom` (registry id) + `copy` ({settings, hotkeys, plugins,
  // themes, snippets} booleans) seed the new vault's .jasper/ from that vault.
  // Optional `mode` ('strict' | 'use_existing' | 'overwrite') controls
  // existing-directory conflict handling.
  createVault(parent, name, copyFrom = null, copy = null, mode = null) {
    this._resourcePrefixCache = null; // token rotates on vault change (see getResourcePrefix)
    const args = { parent, name };
    if (copyFrom) { args.copyFrom = copyFrom; args.copy = copy || {}; }
    if (mode) { args.mode = mode; }
    return window.__TAURI__.core.invoke('create_vault', args)
      .catch(err => { throw _normaliseError(err); });
  },

  // Inspect a proposed `<parent>/<name>` target before resolving an AlreadyExists
  // conflict in the vault creation modal.
  inspectVaultTarget(parent, name) {
    return window.__TAURI__.core.invoke('inspect_vault_target', { parent, name })
      .catch(err => { throw _normaliseError(err); });
  },

  // Launch-time flags (`{ no_vault_mode }`).
  getStartupFlags() {
    return window.__TAURI__.core.invoke('get_startup_flags')
      .catch(err => { throw _normaliseError(err); });
  },

  // Prompt for a parent folder via the native OS dialog (used by the vault
  // manager's "Create new vault" flow). Falls back to window.prompt when the
  // Tauri dialog plugin is unavailable (headless tests inject their own stub).
  async pickFolder() {
    const dialog = window.__TAURI__ && window.__TAURI__.dialog;
    if (dialog && typeof dialog.open === 'function') {
      const p = await dialog.open({ directory: true, multiple: false });
      return p && String(p).trim() ? String(p).trim() : null;
    }
    const p = window.prompt('Enter the parent folder path:');
    return p && String(p).trim() ? String(p).trim() : null;
  },

  // Remove a vault from the registry by id. Returns true if removed, false if
  // absent or currently open (open vaults can't be removed).
  removeVault(id) {
    return window.__TAURI__.core.invoke('remove_vault', { id })
      .catch(err => { throw _normaliseError(err); });
  },

  // List all registered vaults: [{ id, path, ts, open, temporary, here }].
  // `open`: some window shows it. `here`: this one does.
  listVaults() {
    return window.__TAURI__.core.invoke('list_vaults')
      .catch(err => { throw _normaliseError(err); });
  },

  // Open a vault by id (preferred) or path. Marks it open in the registry and
  // returns the flat file tree (Vec<FileNode>).
  openVault(idOrPath) {
    this._resourcePrefixCache = null; // token rotates on vault change (see getResourcePrefix)
    return window.__TAURI__.core.invoke('open_vault', { idOrPath })
      .catch(err => { throw _normaliseError(err); });
  },

  // Close the currently-open vault (marks it closed in the registry).
  closeVault() {
    this._resourcePrefixCache = null; // token rotates on vault close (see getResourcePrefix)
    return window.__TAURI__.core.invoke('close_vault')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Multi-window (EH-0002) ─────────────────────────────
  // Consume the single-leaf subtree `open_floating_leaf` stashed for this
  // window's label. Called once by a floating window's own boot sequence
  // (main.js); the backend removes the entry on read, so calling this twice
  // for the same label returns null the second time.
  takeFloatingSubtree(label) {
    return window.__TAURI__.core.invoke('take_floating_subtree', { label })
      .catch(err => { throw _normaliseError(err); });
  },

  // Spawn a detached OS-level window hosting a single leaf's subtree
  // (EH-0002/EH-0004). `bounds` mirrors the persisted FloatingWindow shape
  // (x, y, width, height, maximized); missing fields fall back to a sane
  // default window size/position. Returns the new window's label.
  openFloatingLeaf(subtree, bounds) {
    bounds = bounds || {};
    // Finite-guard, not `||`: a persisted width/height of 0 is preserved by
    // _deserializeFloatingWindow (Number.isFinite) and must not be clobbered
    // back to the default here — keep both sides' zero semantics in sync.
    const num = (v, d) => (typeof v === 'number' && Number.isFinite(v) ? v : d);
    return window.__TAURI__.core.invoke('open_floating_leaf', {
      subtree,
      x: num(bounds.x, 0),
      y: num(bounds.y, 0),
      width: num(bounds.width, 640),
      height: num(bounds.height, 480),
      maximized: !!bounds.maximized,
    }).then(label => {
      // Two windows can now write one file: follow the other's changes from
      // here on (a closed pop-out's last save may still be news to this one).
      state.sharesVault = true;
      return label;
    }, err => { throw _normaliseError(err); });
  },

  // Close this window's pop-outs, each after it saved. `force`: without asking.
  // Returns { outcome: 'closed'|'kept'|'stuck', closed: [{ label, state }] }.
  closePopouts(force) {
    return window.__TAURI__.core.invoke('close_popouts', { force })
      .catch(err => { throw _normaliseError(err); });
  },

  // From a pop-out: what it shows now, for the owner's layout file.
  popoutReport(tree) {
    return window.__TAURI__.core.invoke('popout_report', { tree })
      .catch(err => { throw _normaliseError(err); });
  },

  // From a closing pop-out: 'saving' | 'asking' | 'kept'.
  popoutCloseReply(reply) {
    return window.__TAURI__.core.invoke('popout_close_reply', { reply })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Vault windows (one vault per top-level window) ─────
  // The vault the backend handed this window at spawn (cold-start reopen or
  // "open in new window"); null when none. Keyed by the Rust-side window
  // label, taken once.
  takeWindowBootVault() {
    return window.__TAURI__.core.invoke('take_window_boot_vault')
      .catch(err => { throw _normaliseError(err); });
  },

  // Focus the window that has vault `id` open, else spawn a new window for
  // it. Resolves to that window's label.
  openVaultWindow(id) {
    return window.__TAURI__.core.invoke('open_vault_window', { id })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Note import (commands/importer.rs) ─────────────────
  // The source path never crosses IPC: importPickSource opens the native
  // picker in Rust and parks the path there; JS only sees a display name.
  importFormats() {
    return window.__TAURI__.core.invoke('import_formats')
      .catch(err => { throw _normaliseError(err); });
  },

  // kind: 'file' | 'folder'. format null = auto-detect.
  // Resolves null (cancelled) or { name, detectedFormat }.
  importPickSource(format, kind) {
    return window.__TAURI__.core.invoke('import_pick_source', { format: format || null, kind })
      .catch(err => { throw _normaliseError(err); });
  },

  // options: { outputFolder, duplicates: 'create-copy'|'skip'|'update' }.
  importRun(format, options) {
    return window.__TAURI__.core.invoke('import_run', { format, options })
      .catch(err => { throw _normaliseError(err); });
  },

  importCancel() {
    return window.__TAURI__.core.invoke('import_cancel')
      .catch(err => { throw _normaliseError(err); });
  },

  // Per-window import events. Each resolves to an unlisten function.
  onImportProgress(handler) {
    return listenThisWindow('vault://import-progress', e => handler(e && e.payload));
  },
  onImportLog(handler) {
    return listenThisWindow('vault://import-log', e => handler(e && e.payload));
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
};

// Listen for a per-vault event (vault://*, cli://*) on THIS window only.
// Each window has its own vault, and the backend emits these with a
// window-label filter; a global `event.listen` registers an "any target"
// listener that Tauri delivers every window's events to regardless of that
// filter, so vault listeners must register on the current webview window.
// Falls back to the global listener outside the Tauri webview (headless
// fixtures stub only `__TAURI__.event`).
function listenThisWindow(name, handler) {
  const t = window.__TAURI__;
  const ww = t && t.webviewWindow;
  if (ww && typeof ww.getCurrentWebviewWindow === 'function') {
    return ww.getCurrentWebviewWindow().listen(name, handler);
  }
  return t.event.listen(name, handler);
}
