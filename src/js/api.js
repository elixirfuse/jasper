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
let _resourcePrefixCache = null;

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
    _resourcePrefixCache = null; // token rotates on vault change (see getResourcePrefix)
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
    _resourcePrefixCache = null; // token rotates on vault change (see getResourcePrefix)
    return window.__TAURI__.core.invoke('open_vault', { idOrPath })
      .catch(err => { throw _normaliseError(err); });
  },

  // Close the currently-open vault (marks it closed in the registry).
  closeVault() {
    _resourcePrefixCache = null; // token rotates on vault close (see getResourcePrefix)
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
  // The first successful call caches the prefix so repeated getResourceUrl()
  // builds (one per media embed in every rendered reading view) don't each
  // round-trip to the backend. The backend ROTATES the session token on every
  // vault open/close (helpers.rs, registry.rs) so stale URLs 403 — so the
  // cache MUST be invalidated on those transitions. setVault/openVault/
  // closeVault below each null it out; without that, embeds in a vault opened
  // after the first would keep minting URLs under the previous vault's token
  // and 403 until a full page reload.
  getResourcePrefix() {
    if (_resourcePrefixCache !== null) {
      return Promise.resolve(_resourcePrefixCache);
    }
    return window.__TAURI__.core.invoke('get_resource_prefix')
      .then(prefix => {
        // Defensive: backend should always return a non-empty string; if it
        // didn't (older build, mock that returned null), don't poison the cache
        // — leave it null so a later call can retry.
        if (typeof prefix === 'string' && prefix.length > 0) {
          _resourcePrefixCache = prefix;
        }
        return prefix;
      })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── jasper-vault:// resource URL builder (§3 frontend URL translation) ──
  // Build a fully-qualified `jasper-vault://<token>/<relPath>?mtime=<mtime>`
  // URL for a vault-relative media path. Used by reading_view.js's
  // _rewriteMediaSrcs to swap the backend-emitted vault-relative `src` (e.g.
  // `src="Notes/photo.png"`) for one the protocol handler will actually serve.
  //
  // `relPath` MUST be vault-relative (no scheme, no leading `/`, no `..`) —
  // callers gate on _isVaultRelativePath before reaching here. We don't
  // re-check; the protocol handler's resolve_in_vault is the security backstop.
  //
  // `mtime` (optional, ms epoch) is appended as `?mtime=` for cache-busting:
  // when a user replaces an image on disk without renaming it, the new bytes
  // must reach the rendered <img> rather than a stale cached decode. The
  // protocol handler ignores unknown query strings (it strips `?…` before
  // resolving the path), so this is purely a browser-cache key.
  //
  // Percent-encoding: each path segment is encodeURIComponent'd individually
  // (preserving the `/` separators), matching what protocol.rs's
  // percent_decode_path expects to decode. Encoding the whole path would
  // turn `/` into `%2F` and break segment-based resolution.
  //
  // Returns the original `relPath` unchanged if no prefix could be resolved
  // (no vault open, or the warm-up fetch failed and we're outside the Tauri
  // runtime) — embeds then degrade to a broken-image icon rather than crashing
  // the render, and headless fixtures that don't mock get_resource_prefix
  // still see the raw vault-relative path in their assertions.
  async getResourceUrl(relPath, mtime) {
    const prefix = await this.getResourcePrefix();
    if (!prefix) return relPath;
    // Encode each segment exactly once. The src may already be percent-encoded
    // (pulldown-cmark percent-encodes markdown image URLs, so a plain
    // `![](Notes/my photo.png)` reaches us as `Notes/my%20photo.png`) or raw
    // (our own `![[…]]` rewrite emits raw paths). decodeURIComponent-then-
    // encodeURIComponent normalises both to one encoding; a segment that isn't
    // valid %-encoding (a literal `%` in a filename) makes decode throw, so we
    // fall back to encoding the raw segment.
    const encoded = relPath.split('/').map(seg => {
      let decoded = seg;
      try { decoded = decodeURIComponent(seg); } catch (_e) { /* literal %, encode as-is */ }
      return encodeURIComponent(decoded);
    }).join('/');
    const cacheBust = (typeof mtime === 'number' && mtime > 0) ? `?mtime=${mtime}` : '';
    return `${prefix}${encoded}${cacheBust}`;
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

  // Create a new binary attachment (image/audio/video). Byte-array twin of
  // createNote: same serialized-worker path + containment guard, but skips
  // the metadata cache (attachments aren't .md). Caller resolves the target
  // rel via resolveAttachmentPath() first. `bytes` is a Uint8Array; Tauri's
  // default IPC serializes it as a JSON number-array (~3-4× bandwidth bloat,
  // fine for KB-to-low-MB screenshots where file-write latency dominates).
  // Raw ArrayBuffer IPC is the documented escalation path if a future
  // large-buffer use case needs it — note that in Tauri v2 a raw
  // `application/octet-stream` body is mutually exclusive with named command
  // args, so it would need a parallel `tauri::ipc::Request`-based command
  // that smuggles `rel`/`mtime` through headers, not a tweak to this command.
  // Returns FileNode.
  createAttachment(rel, bytes) {
    return window.__TAURI__.core.invoke('create_attachment', { rel, contents: bytes })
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

// ── Attachment path resolution (EH-0011 §8) ────────────────
// Pure helper: combines the per-vault attachment config keys
// (already in state.vaultConfig from get_vault_config, no new command) with an
// optional active-note path + a filename to produce a vault-relative target
// path for api.createAttachment(). Matches the three Obsidian routing modes:
//   - 'vault'     → <filename> at the vault root
//   - 'current'   → sibling of the active note (its parent folder)
//   - 'subfolder' → inside the configured subfolder (default 'attachments'),
//                   created on demand by the caller before the write
// Falls back to 'vault' for an unknown/missing location, and to the basename
// of `filename` if a path sneaks in. Exported globally so the future paste-
// of-media card can call it without re-reading the config.
function resolveAttachmentPath(filename, activeNotePath) {
  const cfg = (typeof state !== 'undefined' && state.vaultConfig) || {};
  const location = cfg.attachment_default_location || 'vault';
  const justName = _basenameOf(filename);
  switch (location) {
    case 'current': {
      if (!activeNotePath) return justName;
      const slash = activeNotePath.lastIndexOf('/');
      const dir = slash >= 0 ? activeNotePath.slice(0, slash) : '';
      return dir ? `${dir}/${justName}` : justName;
    }
    case 'subfolder': {
      const sub = cfg.attachment_subfolder_path || 'attachments';
      return `${sub}/${justName}`;
    }
    case 'vault':
    default:
      // Unknown location → safe default (vault root).
      return justName;
  }
}

// Filename basename without extension ('a/b.png' → 'b.png'). Internal helper
// for resolveAttachmentPath; not exported (the editor-facing basename without
// extension lives in properties.js as _basename, with different semantics).
function _basenameOf(path) {
  if (!path) return '';
  const slash = path.lastIndexOf('/');
  return slash >= 0 ? path.slice(slash + 1) : path;
}
