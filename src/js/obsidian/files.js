/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/files.js
   Part of the Obsidian API shim.
   ═══════════════════════════════════════════════════════ */

'use strict';

// ── TAbstractFile / TFile / TFolder ────────────────────────────────────

class TAbstractFile {
  constructor(vault, path) {
    this.vault = vault;
    this.path = path;
    this.name = path.split('/').pop() || '';
    this.parent = null;
    this.stat = { ctime: 0, mtime: 0, size: 0 };
  }
  getParentPrefix() {
    const idx = this.path.lastIndexOf('/');
    return idx === -1 ? '' : this.path.slice(0, idx + 1);
  }
}

class TFile extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    const dot = this.name.lastIndexOf('.');
    this.extension = dot === -1 ? '' : this.name.slice(dot + 1);
    this.basename = dot === -1 ? this.name : this.name.slice(0, dot);
    _applyCachedStat(this);
  }
}

// Stat comes from the metadata cache's mirror (snapshot + watcher updates).
// Re-applied on every lookup, because one TFile instance now lives as long
// as its path does and must not keep the stat it was built with.
function _applyCachedStat(file) {
  const cachedStat = file.vault?.app?.metadataCache?._fileStats?.get(file.path);
  if (cachedStat) {
    file.stat = {
      ctime: cachedStat.ctime || 0,
      mtime: cachedStat.mtime || 0,
      size: cachedStat.size || 0,
    };
  }
}

// Point an instance (and, for a folder, everything under it) at a new path,
// keeping the object. Obsidian renames in place: plugins hold TFiles in Maps.
function _repath(file, newPath) {
  file.path = newPath;
  file.name = newPath.split('/').pop() || '';
  if (file instanceof TFile) {
    const dot = file.name.lastIndexOf('.');
    file.extension = dot === -1 ? '' : file.name.slice(dot + 1);
    file.basename = dot === -1 ? file.name : file.name.slice(0, dot);
  }
}

class TFolder extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    this.children = [];
  }
  isRoot() { return this.path === '' || this.path === '/'; }
}

// The vault's held instance for a path (see Vault._tree), for code outside
// Vault that hands files to plugins (metadata cache events, link lookups).
function _heldFile(vault, path) {
  return typeof vault?._fileForEvent === 'function' ? vault._fileForEvent(path) : new TFile(vault, path);
}

function _normVaultRel(p) {
  if (typeof normalizePath === 'function') {
    const n = normalizePath(p);
    return n === '/' ? '' : n;
  }
  return String(p || '').replace(/\\/g, '/').replace(/^\/+|\/+$/g, '');
}

// ── Vault ──────────────────────────────────────────────────────────────

class Vault extends Events {
  constructor(app) {
    super();
    this.app = app;
    this.adapter = new FileSystemAdapter(app);
  }
  getName() {
    return this.app.vaultName || '';
  }
  // ── One instance per path ──
  // The tree is built from app._fileList (folders carry a trailing '/') and
  // rebuilt lazily when that list is replaced (watcher reload, delete) or
  // grows (create), or after a rename. A rebuild REUSES the instance already
  // held for a path, so `a === b` holds across calls and across reloads.
  // Instances of paths that left the list are dropped, except the last
  // rebuild's, kept in _recentlyRemoved so a 'delete' event can still hand
  // plugins the object they stored.
  _tree() {
    const list = Array.isArray(this.app._fileList) ? this.app._fileList : [];
    const t = this._treeState;
    if (t && !this._treeDirty && t.list === list && t.len === list.length) return t;
    return this._rebuildTree(list);
  }
  _rebuildTree(list) {
    const prev = this._treeState ? this._treeState.byPath : new Map();
    const byPath = new Map();
    const reuse = (path, Cls) => {
      const old = prev.get(path);
      return old instanceof Cls ? old : new Cls(this, path || '/');
    };
    const root = reuse('', TFolder);
    root.parent = null;
    root.children.length = 0;
    byPath.set('', root);
    const ensureFolder = (path) => {
      const hit = byPath.get(path);
      if (hit instanceof TFolder) return hit;
      const slash = path.lastIndexOf('/');
      const parent = ensureFolder(slash === -1 ? '' : path.slice(0, slash));
      const folder = reuse(path, TFolder);
      folder.children.length = 0;
      folder.parent = parent;
      parent.children.push(folder);
      byPath.set(path, folder);
      return folder;
    };
    for (const entry of list) {
      if (typeof entry !== 'string') continue;
      const norm = _normVaultRel(entry);
      if (!norm) continue;
      if (entry.endsWith('/')) { ensureFolder(norm); continue; }
      if (byPath.has(norm)) continue;
      const slash = norm.lastIndexOf('/');
      const parent = ensureFolder(slash === -1 ? '' : norm.slice(0, slash));
      const file = reuse(norm, TFile);
      file.parent = parent;
      _applyCachedStat(file);
      parent.children.push(file);
      byPath.set(norm, file);
    }
    const removed = new Map();
    for (const [path, f] of prev) if (byPath.get(path) !== f) removed.set(path, f);
    this._recentlyRemoved = removed;
    this._treeState = { list, len: list.length, root, byPath };
    this._treeDirty = false;
    return this._treeState;
  }
  // Move held instances from oldPath (and below it) to newPath, so the next
  // rebuild finds them under their new keys.
  _rekeyTree(oldPath, newPath) {
    const t = this._treeState;
    if (!t) return;
    const moved = [];
    for (const [path, f] of t.byPath) {
      if (path === oldPath || path.startsWith(oldPath + '/')) moved.push([path, f]);
    }
    for (const [path] of moved) t.byPath.delete(path);
    for (const [path, f] of moved) {
      const next = newPath + path.slice(oldPath.length);
      _repath(f, next);
      t.byPath.set(next, f);
    }
    this._treeDirty = true;
  }
  // The held instance for a path, or null. Internal callers (metadata cache,
  // watcher events) use _fileForEvent instead, which never returns null.
  _fileAt(path) {
    const norm = _normVaultRel(path);
    const f = this._tree().byPath.get(norm) || null;
    if (f instanceof TFile) _applyCachedStat(f);
    return f;
  }
  // The instance to hand a plugin in an event for `path`: the held one, the
  // one just removed (for 'delete'), or a fresh TFile for a path the tree
  // does not know (a dot-path, a file the list has not caught up with).
  _fileForEvent(path) {
    const norm = _normVaultRel(path);
    return this._fileAt(norm) || this._recentlyRemoved?.get(norm) || new TFile(this, norm);
  }
  getRoot() {
    return this._tree().root;
  }
  getAbstractFileByPath(path) {
    const norm = _normVaultRel(path);
    if (!norm) return this.getRoot();
    return this._fileAt(norm);
  }
  // Excalidraw creates its folders through this. Exact match first, then the
  // first path that matches ignoring case (list order, so deterministic).
  getAbstractFileByPathInsensitive(path) {
    const exact = this.getAbstractFileByPath(path);
    if (exact) return exact;
    const lower = _normVaultRel(path).toLowerCase();
    for (const [p, f] of this._tree().byPath) {
      if (p.toLowerCase() === lower) return this._fileAt(p) || f;
    }
    return null;
  }
  // `path` has no extension. Obsidian numbers a taken name: 'Note 1.md'. Case
  // is ignored, as on most disks. Templater names its new notes with this.
  getAvailablePath(path, extension) {
    const base = _normVaultRel(path);
    const suffix = extension ? `.${extension}` : '';
    let candidate = base + suffix;
    for (let n = 1; this.getAbstractFileByPathInsensitive(candidate); n++) candidate = `${base} ${n}${suffix}`;
    return candidate;
  }
  getFileByPath(path) {
    const f = this.getAbstractFileByPath(path);
    return f instanceof TFile ? f : null;
  }
  getFolderByPath(path) {
    const f = this.getAbstractFileByPath(path);
    return f instanceof TFolder ? f : null;
  }
  static recurseChildren(root, callback) {
    if (!root || typeof callback !== 'function') return;
    callback(root);
    if (root instanceof TFolder || Array.isArray(root.children)) {
      for (const child of root.children || []) {
        Vault.recurseChildren(child, callback);
      }
    }
  }
  recurseChildren(root, callback) {
    for (const child of root.children) {
      callback(child);
      if (child instanceof TFolder) this.recurseChildren(child, callback);
    }
  }
  getMarkdownFiles() {
    return this.getAllFiles().filter(f => f.extension === 'md');
  }
  getAllFiles() {
    const out = [];
    for (const f of this._tree().byPath.values()) {
      if (f instanceof TFile) { _applyCachedStat(f); out.push(f); }
    }
    return out;
  }
  getFiles() {
    return this.getAllFiles();
  }
  getConfig(key) {
    if (this._configOverrides && Object.prototype.hasOwnProperty.call(this._configOverrides, key)) {
      return this._configOverrides[key];
    }
    const vc = (typeof state !== 'undefined' && state?.vaultConfig) || {};
    const map = {
      accentColor: vc.accent_color,
      // The color scheme, in Obsidian's words. App-wide in jasper.
      theme: { dark: 'obsidian', light: 'moonstone' }[(typeof state !== 'undefined' && state?.settings?.theme) || ''] || 'system',
      baseFontSize: vc.font_size ?? 16,
      cssTheme: vc.css_theme || '',
      vimMode: !!vc.vim_mode,
      spellcheck: vc.spellcheck ?? true,
      readableLineLength: vc.readable_line_length ?? true,
      // Obsidian packs the attachment mode into this one value, and plugins
      // read it directly: '/' = vault root, './' = the note's own folder,
      // anything else = that vault folder. Same mapping as docs/VAULT.md and
      // the app's own resolveAttachmentPath (api_io.js): keep them in step.
      attachmentFolderPath: vc.attachment_default_location === 'current' ? './'
        : vc.attachment_default_location === 'subfolder' ? (vc.attachment_subfolder_path || 'attachments')
        : '/',
      // Obsidian's values are root | current | folder; jasper stores
      // default_note_location as vault | current | specific (modals_note.js).
      newFileLocation: vc.default_note_location === 'current' ? 'current'
        : vc.default_note_location === 'specific' ? 'folder'
        : 'root',
      newFileFolderPath: typeof vc.new_note_folder === 'string' ? vc.new_note_folder.replace(/\/+$/, '') : '',
      useTab: vc.use_tab ?? true,
      tabSize: vc.tab_size ?? 4,
      livePreview: vc.live_preview ?? true,
      strictLineBreaks: !!vc.strict_line_breaks,
      defaultViewMode: vc.default_view_mode === 'reading' ? 'preview' : 'source',
      showLineNumber: !!vc.show_line_numbers,
      foldHeading: vc.fold_heading ?? true,
      foldIndent: vc.fold_indent ?? true,
      smartIndentList: vc.smart_indent_lists ?? true,
    };
    if (key === undefined) return map; // see `config`
    return Object.prototype.hasOwnProperty.call(map, key) ? map[key] : vc[key];
  }
  setConfig(key, value) {
    // These two change what the user sees, so they go through the app's own
    // settings and are kept. Everything else lasts for the session.
    if (key === 'theme') {
      const scheme = { obsidian: 'dark', moonstone: 'light', system: 'system' }[value];
      if (scheme && typeof state !== 'undefined' && state.settings && state.settings.theme !== scheme) {
        state.settings.theme = scheme;
        if (typeof applyColorScheme === 'function') applyColorScheme();
        if (typeof _persistSettings === 'function') _persistSettings();
      }
    } else if (key === 'baseFontSize') {
      const size = Math.round(Number(value));
      if (Number.isFinite(size) && size > 0 && typeof adjustEditorFontSize === 'function') {
        adjustEditorFontSize(size - _currentEditorFontSize());
      }
    } else {
      this._configOverrides ||= Object.create(null);
      this._configOverrides[key] = value;
    }
    this.trigger('config-changed', key);
  }
  // Obsidian's settings object. Outliner spreads it, Kanban wraps it, Homepage
  // reads defaultViewMode: a value is looked up when it is read.
  get config() {
    const out = {};
    for (const key of new Set([...Object.keys(this.getConfig()), ...Object.keys(this._configOverrides || {})])) {
      Object.defineProperty(out, key, {
        enumerable: true, configurable: true,
        get: () => this.getConfig(key),
        set: (value) => this.setConfig(key, value),
      });
    }
    return out;
  }
  // On disk, like adapter.exists (Templater waits for a new file with it).
  async exists(path, sensitive) {
    return this.adapter.exists(normalizePath(String(path ?? '')), sensitive);
  }
  // `file`: the note the attachment is for. Creates the folder when missing.
  async getAvailablePathForAttachments(name, extension, file) {
    const suffix = extension ? `.${extension}` : '';
    return this.app.fileManager.getAvailablePathForAttachment(`${name}${suffix}`, file?.path);
  }
  // Root first, then every folder and file (Obsidian includes the root).
  getAllLoadedFiles() {
    const out = [];
    for (const f of this._tree().byPath.values()) {
      if (f instanceof TFile) _applyCachedStat(f);
      out.push(f);
    }
    return out;
  }
  // Every folder in the vault, parents and children wired (the same held
  // instances as getAbstractFileByPath). Folders come from the explicit
  // trailing-'/' entries plus the implicit parents of every file path.
  getAllFolders(includeRoot) {
    const out = [];
    for (const f of this._tree().byPath.values()) {
      if (f instanceof TFolder && (includeRoot || !f.isRoot())) out.push(f);
    }
    return out;
  }
  // NOTE: every Vault mutation routes through the `api.*` wrappers
  // (api_io.js) — NOT raw invokeApi.
  async create(path, data = '', _options) {
    const rel = _normVaultRel(path);
    await api.createNote(rel, data);
    if (Array.isArray(this.app._fileList) && !this.app._fileList.includes(rel)) {
      this.app._fileList.push(rel);
    }
    if (rel.endsWith('.md') && typeof this.app.metadataCache?._indexLocal === 'function') {
      this.app.metadataCache._indexLocal(rel, String(data ?? ''));
    }
    const f = this._fileForEvent(rel);
    this.trigger('create', f);
    return f;
  }
  async createBinary(path, data, _options) {
    const rel = _normVaultRel(path);
    await api.createAttachment(rel, new Uint8Array(data));
    if (Array.isArray(this.app._fileList) && !this.app._fileList.includes(rel)) {
      this.app._fileList.push(rel);
    }
    const f = this._fileForEvent(rel);
    this.trigger('create', f);
    return f;
  }
  async createFolder(path) {
    const rel = _normVaultRel(path);
    await api.createFolder(rel);
    const dir = rel.endsWith('/') ? rel : rel + '/';
    if (Array.isArray(this.app._fileList) && !this.app._fileList.includes(dir)) {
      this.app._fileList.push(dir);
    }
    const folder = this.getFolderByPath(rel) || new TFolder(this, rel);
    this.trigger('create', folder);
    return folder;
  }
  async read(file) {
    return await api.readFile(file.path);
  }
  async readBinary(file) {
    const bytes = await api.readFileBinary(file.path);
    return bytes.buffer;
  }
  cachedRead(file) { return this.read(file); }
  async modify(file, data, _options) {
    await this._modify(file, data, null);
  }
  // `base`: what the write may replace (see api.writeFile). When a tab saves
  // itself through here (TextFileView) it is that tab, which needs no refresh.
  async _modify(file, data, base) {
    // A save of the open note between this write and the refresh would be
    // refused as an outside edit.
    const release = typeof _holdTabSaves === 'function' ? _holdTabSaves(file.path, base) : null;
    try {
      await api.writeFile(file.path, data, base || undefined);
      // Our own write is hidden from the watcher, so an open editor would keep
      // the old text and save it back over this one.
      if (typeof _refreshOpenTabsForPath === 'function') await _refreshOpenTabsForPath(file.path, base);
    } finally {
      if (release) release();
    }
    if (file.path.endsWith('.md') && typeof this.app.metadataCache?._indexLocal === 'function') {
      this.app.metadataCache._indexLocal(file.path, String(data ?? ''));
    }
    this.trigger('modify', this._fileForEvent(file.path));
  }
  async modifyBinary(file, data, _options) {
    await api.writeFileBinary(file.path, new Uint8Array(data));
    this.trigger('modify', this._fileForEvent(file.path));
  }
  async append(file, data, options) {
    await this.process(file, (existing) => existing + data, options);
  }
  // One read-edit-write per file at a time: two calls that overlap would both
  // start from the same text, and the second write would drop the first.
  process(file, fn, options) {
    const queues = (this._processQueues ??= new Map());
    const path = file.path;
    const run = (queues.get(path) || Promise.resolve())
      .then(() => this._processNow(file, fn, options));
    const settled = run.catch(() => {}); // a failed call must not block the next
    queues.set(path, settled);
    settled.then(() => { if (queues.get(path) === settled) queues.delete(path); });
    return run;
  }
  async _processNow(file, fn, _options) {
    for (let tries = 1; ; tries++) {
      // Start from what the user typed, not the last autosave: the refresh after
      // the write reloads the editor from this result. note_composer.js loads later.
      if (typeof _saveOpenTabsForPath === 'function') await _saveOpenTabsForPath(file.path);
      const existing = await this.read(file);
      const result = fn(existing);
      try {
        await this._modify(file, result, { _diskText: existing });
        return result;
      } catch (err) {
        // Written by someone else since the read: edit the new text instead.
        if (err?.code !== 'Changed' || tries >= 3) throw err;
      }
    }
  }
  // Programmatic delete matching Obsidian's Vault.delete(file, force) signature;
  // interactive confirmation lives in app.fileManager.promptForDeletion(file).
  async delete(file, permanent) {
    await api.deleteEntry(file.path, permanent ? 'permanent' : 'trash');
    this._afterDelete(file);
  }
  // Shared tail of delete/trash: drop the path (and everything under it) from
  // the list, then fire 'delete' with the instance plugins already hold.
  _afterDelete(file) {
    const path = _normVaultRel(file.path);
    if (typeof _closeTabsForDeletedPath === 'function') _closeTabsForDeletedPath(path);
    const held = this._fileAt(path);
    const files = held instanceof TFolder
      ? [...this._tree().byPath.values()].filter(f => f instanceof TFile && f.path.startsWith(path + '/')).map(f => f.path)
      : [path];
    if (Array.isArray(this.app._fileList)) {
      this.app._fileList = this.app._fileList.filter(p => {
        const n = _normVaultRel(p);
        return n !== path && !n.startsWith(path + '/');
      });
    }
    // A folder is not in the metadata cache; the files in it are.
    for (const p of files) this.app.metadataCache?._removeFile?.(p);
    this.trigger('delete', held || file);
  }
  async trash(file, system) {
    await api.deleteEntry(file.path, system ? 'system' : 'trash');
    this._afterDelete(file);
  }
  async rename(file, newPath) {
    const oldPath = file.path;
    const normNew = _normVaultRel(newPath);
    const held = this._fileAt(oldPath);
    // Re-point open tabs (and hold their saves meanwhile), or the next save
    // writes the old path and recreates the note. file_tree.js loads later.
    if (typeof _renameWithOpenTabs === 'function') {
      await _renameWithOpenTabs(oldPath, normNew, () => api.renameEntry(oldPath, normNew, true));
    } else {
      await api.renameEntry(oldPath, normNew, true);
    }
    // _renameWithOpenTabs has told us already, unless the path is not listed.
    if (held && held.path === normNew) {
      if (file !== held) _repath(file, normNew);
      return;
    }
    this._noteRenamed(oldPath, normNew, file);
  }
  // The app renamed an entry (file tree, inline title, a plugin, the CLI).
  // Plugins keep the TFile they were given: left on the old path, every later
  // save of a board or drawing went to a file that is no longer there. `file`:
  // the caller's own object for a path the tree does not list.
  _noteRenamed(oldPath, normNew, file) {
    const held = this._fileAt(oldPath);
    if (!held && !file) return;
    this._rekeyTree(oldPath, normNew);
    if (file && file !== held) _repath(file, normNew);
    // A folder's own entry is 'old/' and its contents 'old/...': move all of
    // them, or the renamed folder's files vanish from the tree.
    if (Array.isArray(this.app._fileList)) {
      const list = this.app._fileList;
      let found = false;
      for (let i = 0; i < list.length; i++) {
        const p = list[i];
        if (p === oldPath || p === oldPath + '/' || p.startsWith(oldPath + '/')) {
          list[i] = normNew + p.slice(oldPath.length);
          found = true;
        }
      }
      if (!found) list.push((held || file) instanceof TFolder ? normNew + '/' : normNew);
    }
    this.app.metadataCache?._renamePath?.(oldPath, normNew);
    window._renameTreeAdditions?.(oldPath, normNew);
    this.trigger('rename', held || file, oldPath);
  }
  // `file`: a file or a folder with everything in it. Never over an existing
  // entry (the backend would store a binary under another name instead).
  async copy(file, newPath) {
    const target = newPath ? _normVaultRel(newPath) : file.path.replace(/(\.\w+)?$/, ' (copy)$1');
    if (await this.adapter.exists(target)) throw new Error(`File already exists: ${target}`);
    if (file instanceof TFolder) {
      if (target.startsWith(file.path + '/')) throw new Error('Cannot copy a folder into itself.');
      const folder = await this.createFolder(target);
      for (const child of [...file.children]) await this.copy(child, `${target}/${child.name}`);
      return folder;
    }
    if (/\.md$/i.test(file.path)) return this.create(target, await this.read(file));
    return this.createBinary(target, await this.readBinary(file));
  }
  getResourcePath(file) {
    const prefix = this.app._resourceToken || '';
    // A bare '#' or '?' in a file name would end the path of the URL.
    const path = (file?.path || '').replace(/^\/+/, '').split('/').map(encodeURIComponent).join('/');
    if (prefix.includes('://')) {
      return (prefix.endsWith('/') ? prefix : prefix + '/') + path;
    }
    const vaultRoot = this.app._vaultRoot || '';
    return `jasper-vault://${prefix}${vaultRoot}/${path}`;
  }
}
