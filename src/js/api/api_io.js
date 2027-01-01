/* ═══════════════════════════════════════════════════════
   JASPER UI — api_io.js
   Tauri command wrappers for file I/O, search, backlinks, graph, and metadata.
   ═══════════════════════════════════════════════════════ */

'use strict';

Object.assign(api, {
  // Re-read the currently open vault's flat file tree; returns Vec<FileNode>.
  // The backend sorts per directory by the explorer's sort mode, so every
  // caller (watcher reload, rename, boot) gets the same depth-first order.
  readVaultTree() {
    const sort = (typeof state !== 'undefined' && state.treeSortMode) || 'alpha';
    return window.__TAURI__.core.invoke('read_vault_tree', { sort })
      .catch(err => { throw _normaliseError(err); });
  },

  // Read a file's text contents by vault-relative path.
  readFile(rel) {
    return window.__TAURI__.core.invoke('read_file', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // File stat for a vault-relative path: { size, mtime_ms, ctime_ms }.
  getFileStat(rel) {
    return window.__TAURI__.core.invoke('get_file_stat', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // List ONE vault folder, dot-folders included ('' is the root):
  // { entries: [{ name, kind: 'file' | 'folder', size, mtime_ms }], truncated }.
  listDir(rel) {
    return window.__TAURI__.core.invoke('list_dir', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // Vault-wide filesystem info: { case_insensitive, watched }.
  getVaultFsInfo() {
    return window.__TAURI__.core.invoke('get_vault_fs_info')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── jasper-vault:// resource prefix (EH-0003) ──────────
  // Return the URL prefix the frontend prepends to vault-relative media paths
  // to build jasper-vault:// resource URLs.
  getResourcePrefix() {
    if (this._resourcePrefixCache !== null) {
      return Promise.resolve(this._resourcePrefixCache);
    }
    return window.__TAURI__.core.invoke('get_resource_prefix')
      .then(prefix => {
        if (typeof prefix === 'string' && prefix.length > 0) {
          this._resourcePrefixCache = prefix;
        }
        return prefix;
      })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── jasper-vault:// resource URL builder (§3 frontend URL translation) ──
  // Build a fully-qualified `jasper-vault://<token>/<relPath>?mtime=<mtime>`
  // URL for a vault-relative media path. The path is a file name as it is on
  // disk: a '%' in it is part of the name (the handler decodes once). Markdown
  // links are decoded by their caller (_rewriteMediaSrcs).
  async getResourceUrl(relPath, mtime) {
    const prefix = await this.getResourcePrefix();
    if (!prefix) return relPath;
    const encoded = relPath.split('/').map(encodeURIComponent).join('/');
    const cacheBust = (typeof mtime === 'number' && mtime > 0) ? `?mtime=${mtime}` : '';
    return `${prefix}${encoded}${cacheBust}`;
  },

  // Overwrite an *existing* file. `base` is whatever holds, in `_diskText`, the
  // text the edit started from (a tab): the backend refuses with `Changed` when
  // the file holds something else by now. Taken here, together with `contents`,
  // not when a queued write is sent: a merge moves `_diskText` on meanwhile, and
  // the older text would then pass for the merged one. Behind another write of
  // the same `base` it is what that one leaves (`_queuedText`).
  // Without `base` the write goes over anything.
  writeFile(rel, contents, base) {
    const from = base && (base._queuedText ?? base._diskText);
    if (base) base._queuedText = contents;
    return _serialWrite(rel, async () => {
      try {
        await window.__TAURI__.core.invoke('write_file', { rel, contents, expected: typeof from === 'string' ? from : null });
        if (base) base._diskText = contents;
      } finally {
        if (base && base._queuedText === contents) delete base._queuedText;
      }
    }).catch(err => { throw _normaliseError(err); });
  },

  // Read a vault-relative file's raw bytes (binary twin of readFile). Returns
  // a Uint8Array. Size-capped at 100 MB on the backend. Backs the Obsidian
  // shim's Vault.readBinary so plugin binary reads go through the same
  // containment + cap as every other file read.
  readFileBinary(rel) {
    return window.__TAURI__.core.invoke('read_file_binary', { rel })
      .then(bytes => bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes))
      .catch(err => { throw _normaliseError(err); });
  },

  // Overwrite an *existing* file with raw bytes (binary twin of writeFile).
  // Sends the bytes as a RAW IPC body (not a JSON int-array) plus a
  // percent-encoded `rel` header — same contract as createAttachment, but
  // overwrites instead of creating-new-with-suffix. Size-capped at 100 MB.
  writeFileBinary(rel, bytes) {
    const body = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    return _serialWrite(rel, () => window.__TAURI__.core.invoke('write_file_binary', body, {
      headers: { rel: encodeURIComponent(rel) },
    })).catch(err => { throw _normaliseError(err); });
  },

  // Create a new note; errors if the path already exists. Returns FileNode.
  createNote(rel, contents = '') {
    return window.__TAURI__.core.invoke('create_note', { rel, contents })
      .catch(err => { throw _normaliseError(err); });
  },

  // Create a new binary attachment (image/audio/video).
  //
  // Sends the bytes as a RAW IPC body rather than a JSON field: a 5 MB paste
  // as a JSON int-array serializes to ~20 MB of text and parses slowly
  // (EH review #14). `rel` rides along in a header, percent-encoded so a
  // unicode filename survives the ASCII-only header (the backend
  // percent-decodes it).
  createAttachment(rel, bytes) {
    const body = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    return window.__TAURI__.core.invoke('create_attachment', body, {
      headers: { rel: encodeURIComponent(rel) },
    }).catch(err => { throw _normaliseError(err); });
  },

  // Create a new folder (parent must already exist). Returns FileNode.
  createFolder(rel) {
    return window.__TAURI__.core.invoke('create_folder', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // Rename or move an entry within the vault.
  renameEntry(from, to, updateLinks = true) {
    return window.__TAURI__.core.invoke('rename_entry', { from, to, updateLinks })
      .catch(err => { throw _normaliseError(err); });
  },

  // Note Composer: merge one or more notes into target.
  mergeNotes(sources, target, createTarget, deleteMode, extra) {
    const args = Object.assign({ sources, target, createTarget, deleteMode }, extra || {});
    return window.__TAURI__.core.invoke('merge_notes', args)
      .catch(err => { throw _normaliseError(err); });
  },

  // Note Composer: extract UTF-16 selection range into target.
  extractNoteSection(payload) {
    return window.__TAURI__.core.invoke('extract_note_section', payload)
      .catch(err => { throw _normaliseError(err); });
  },

  // Set (value string) or remove (value null) ONE top-level frontmatter
  // property of a .md note; the rest of the file is left byte-identical.
  // Backs Bases Kanban card moves.
  setFrontmatterProperty(rel, key, value) {
    return window.__TAURI__.core.invoke('set_frontmatter_property', { rel, key, value })
      .catch(err => { throw _normaliseError(err); });
  },

  // Resolve a raw [[wikilink]] target to a vault-relative path. `source` is the
  // note the link stands in: a `../` link starts at its folder. With `markdown`
  // the target is the decoded path of a [text](path) link.
  resolveWikilink(target, source, markdown) {
    return window.__TAURI__.core.invoke('resolve_wikilink', {
      target, source: source || null, markdown: !!markdown,
    })
      .catch(err => { throw _normaliseError(err); });
  },

  // Returns BacklinkHit[] for the given file. Pass wantSnippets=false for the
  // count-only path (the badge) so the backend skips reading source files.
  getFileTimes() {
    return window.__TAURI__.core.invoke('get_file_times')
  },

  getUnlinkedMentions(rel) {
    return window.__TAURI__.core.invoke('get_unlinked_mentions', { rel })
  },

  getBacklinks(rel, wantSnippets = true) {
    return window.__TAURI__.core.invoke('get_backlinks', { rel, wantSnippets })
      .catch(err => { throw _normaliseError(err); });
  },

  // Overlay an unsaved editor buffer's [[wikilinks]] into the metadata
  // cache's link maps for `rel`, so a subsequent getBacklinks() call sees a
  // draft edit before it's saved to disk (EH-0012). `rel` need not exist on
  // disk yet (a brand-new unsaved file can still contribute outgoing links).
  overlayDraftLinks(rel, content) {
    return window.__TAURI__.core.invoke('overlay_draft_links', { rel, content })
      .catch(err => { throw _normaliseError(err); });
  },

  // Returns every resolved link edge in the vault.
  getGraphEdges() {
    return window.__TAURI__.core.invoke('get_graph_edges')
      .catch(err => { throw _normaliseError(err); });
  },

  // Returns every (path, tags) pair for indexed .md files — one batched fetch
  // for the graph's tag-coloring mode (§12), instead of N get_file_metadata
  // round-trips. Tags come back verbatim (no '#', case preserved); the graph
  // lowercases for grouping.
  // Vault-wide frontmatter keys with file counts (global Properties view).
  getAllProperties() {
    return window.__TAURI__.core.invoke('get_all_properties')
      .catch(err => { throw _normaliseError(err); });
  },

  // Sanitized .jasper/bookmarks.json `items` array.
  getBookmarks() {
    return window.__TAURI__.core.invoke('get_bookmarks')
      .catch(err => { throw _normaliseError(err); });
  },

  // Persist the full bookmarks `items` array.
  setBookmarks(items) {
    return _serialWrite('.jasper/bookmarks.json', () => window.__TAURI__.core.invoke('set_bookmarks', { items }))
      .catch(err => { throw _normaliseError(err); });
  },

  // File Recovery (local per-device snapshots, commands/recovery.rs).
  getFileRecoverySettings() {
    return window.__TAURI__.core.invoke('get_file_recovery_settings')
      .catch(err => { throw _normaliseError(err); });
  },
  setFileRecoverySettings(settings) {
    return window.__TAURI__.core.invoke('set_file_recovery_settings', { settings })
      .catch(err => { throw _normaliseError(err); });
  },
  listRecoveryFiles() {
    return window.__TAURI__.core.invoke('list_recovery_files')
      .catch(err => { throw _normaliseError(err); });
  },
  listFileSnapshots(rel) {
    return window.__TAURI__.core.invoke('list_file_snapshots', { rel })
      .catch(err => { throw _normaliseError(err); });
  },
  readFileSnapshot(rel, ts) {
    return window.__TAURI__.core.invoke('read_file_snapshot', { rel, ts })
      .catch(err => { throw _normaliseError(err); });
  },
  restoreFileSnapshot(rel, ts) {
    return window.__TAURI__.core.invoke('restore_file_snapshot', { rel, ts })
      .catch(err => { throw _normaliseError(err); });
  },
  clearFileRecovery() {
    return window.__TAURI__.core.invoke('clear_file_recovery')
      .catch(err => { throw _normaliseError(err); });
  },

  getFileTags() {
    return window.__TAURI__.core.invoke('get_file_tags')
      .catch(err => { throw _normaliseError(err); });
  },

  // Returns the parsed metadata for one file from the cache.
  getFileMetadata(rel) {
    return window.__TAURI__.core.invoke('get_file_metadata', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  getVaultMetadataSnapshot() {
    return window.__TAURI__.core.invoke('get_vault_metadata_snapshot')
      .catch(err => { throw _normaliseError(err); });
  },

  getFileCachedMetadata(rel) {
    return window.__TAURI__.core.invoke('get_file_cached_metadata', { rel })
      .catch(err => { throw _normaliseError(err); });
  },

  // mode: "trash" | "permanent" | "system" | "permanent-empty" (empty folder only)
  deleteEntry(rel, mode = 'trash') {
    return window.__TAURI__.core.invoke('delete_entry', { rel, mode })
      .catch(err => { throw _normaliseError(err); });
  },

  // Read `rel` and return sanitized HTML with resolved wikilinks.
  renderMarkdown(rel, subpath = null) {
    return window.__TAURI__.core.invoke('render_markdown', { rel, subpath })
      .catch(err => { throw _normaliseError(err); });
  },

  // Parse editor buffer in Rust for Live Preview (UTF-16 spans + vault link resolution).
  parseLivePreview(content, sourceRel) {
    return window.__TAURI__.core.invoke('parse_live_preview', {
      content,
      sourceRel: sourceRel || null,
    }).catch(err => { throw _normaliseError(err); });
  },

  // Render a Markdown fragment (callout body / note embed) via Rust ammonia-sanitized pipeline.
  // `sourceRel` is the note its relative links start from.
  renderMarkdownFragment(markdown, sourceRel) {
    return window.__TAURI__.core.invoke('render_markdown_fragment', { markdown, sourceRel: sourceRel || null })
      .catch(err => { throw _normaliseError(err); });
  },

  // Render one ```openui block (genui core plugin). Resolves to
  // { root: {type, props} | null, errorCodes: string[] }. No vault access.
  genuiRender(source) {
    return window.__TAURI__.core.invoke('genui_render', { source })
      .catch(err => { throw _normaliseError(err); });
  },

  // The system prompt that teaches an agent Jasper's openui components.
  genuiSystemPrompt() {
    return window.__TAURI__.core.invoke('genui_system_prompt')
      .catch(err => { throw _normaliseError(err); });
  },

  // Resolves to { hits, total, cancelled }: the ranked hits of the best notes, how
  // many hits the vault has, and whether a newer search stopped this one.
  searchVault(query) {
    return window.__TAURI__.core.invoke('search_vault', { query })
      .catch(err => { throw _normaliseError(err); });
  },

  // Parse a `.base` file at `rel` and evaluate its selected view's filters.
  // `view` selects by name (undefined falls back to the file's first view,
  // matching the backend's default). Returns { view_name, columns, rows }.
  queryBase(rel, view) {
    return window.__TAURI__.core.invoke('query_base', { rel, view: view || null })
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Template system (EH-0020) ─────────────────────────
  // Expand a template file: substitute {{title}}/{{date}}/{{time}} and
  // return body + optional frontmatter entries.
  expandTemplate(rel, title, atCursorStart) {
    return window.__TAURI__.core.invoke('expand_template', { rel, title, atCursorStart })
      .catch(err => { throw _normaliseError(err); });
  },

  // Additively merge template frontmatter into a buffer (Rust-side YAML
  // quoting/validation). Resolves to the new text, or null if nothing changed.
  mergeTemplateFrontmatter(content, entries) {
    return window.__TAURI__.core.invoke('merge_template_frontmatter', { content, entries })
      .catch(err => { throw _normaliseError(err); });
  },

  // List .md files in the configured template folder.
  listTemplateFiles() {
    return window.__TAURI__.core.invoke('list_template_files')
      .catch(err => { throw _normaliseError(err); });
  },

  // ── Periodic notes (daily, weekly, monthly, quarterly) ──
  resolvePeriodicNote(period, date = null) {
    return window.__TAURI__.core.invoke('resolve_periodic_note', { period, date })
      .catch(err => { throw _normaliseError(err); });
  },

  openOrCreatePeriodicNote(period, date = null, time = null) {
    return window.__TAURI__.core.invoke('open_or_create_periodic_note', { period, date, time })
      .catch(err => { throw _normaliseError(err); });
  },

  navigatePeriodicNote(period, currentRel, direction, existingOnly = true) {
    return window.__TAURI__.core.invoke('navigate_periodic_note', { period, currentRel, direction, existingOnly })
      .catch(err => { throw _normaliseError(err); });
  },

  setLocaleFirstDay(day) {
    return window.__TAURI__.core.invoke('set_locale_first_day', { day })
      .catch(err => { throw _normaliseError(err); });
  },

  listPeriodicNotes(period) {
    return window.__TAURI__.core.invoke('list_periodic_notes', { period })
      .catch(err => { throw _normaliseError(err); });
  },

  // Delete with optional confirmation gate. When `confirmNeeded` is omitted the
  // per-vault `confirm_delete` setting decides (Rust default true). A permanent
  // delete always confirms: it is the one mode with no recovery path.
  async deleteEntryConfirmed(rel, mode = null, confirmNeeded = undefined) {
    const cfg = state.vaultConfig || {};
    const effectiveMode = mode || cfg.delete_mode || 'system';
    const ask = typeof confirmNeeded === 'boolean'
      ? confirmNeeded
      : (cfg.confirm_delete !== false || effectiveMode === 'permanent');
    if (ask) {
      const confirmed = await showConfirmDeleteDialog(rel);
      if (!confirmed) return false;
    }
    await this.deleteEntry(rel, effectiveMode);
    return true;
  },
});

// Attachment path resolution helper.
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
      return justName;
  }
}

// Filename basename without extension.
function _basenameOf(path) {
  if (!path) return '';
  const slash = path.lastIndexOf('/');
  return slash >= 0 ? path.slice(slash + 1) : path;
}
