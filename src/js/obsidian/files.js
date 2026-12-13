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
    const cachedStat = vault?.app?.metadataCache?._fileStats?.get(path);
    if (cachedStat) {
      this.stat = {
        ctime: cachedStat.ctime || 0,
        mtime: cachedStat.mtime || 0,
        size: cachedStat.size || 0,
      };
    }
  }
}

class TFolder extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    this.children = [];
  }
  isRoot() { return this.path === '' || this.path === '/'; }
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
  getRoot() {
    const root = new TFolder(this, '/');
    root.children = (this.app._fileList || []).map(p => {
      if (p.endsWith('/')) {
        const f = new TFolder(this, p.slice(0, -1));
        f.parent = root;
        return f;
      }
      const f = new TFile(this, p);
      f.parent = root;
      return f;
    });
    return root;
  }
  getAbstractFileByPath(path) {
    const norm = _normVaultRel(path);
    if (!norm) return this.getRoot();
    const list = this.app._fileList || [];
    if (list.includes(norm)) return new TFile(this, norm);
    const dir = norm + '/';
    if (list.some(p => p === dir || p.startsWith(dir))) return new TFolder(this, norm);
    return null;
  }
  getFileByPath(path) {
    const norm = _normVaultRel(path);
    const list = this.app._fileList || [];
    if (norm && list.includes(norm)) return new TFile(this, norm);
    return null;
  }
  getFolderByPath(path) {
    const norm = _normVaultRel(path);
    if (!norm) return this.getRoot();
    const dir = norm + '/';
    const list = this.app._fileList || [];
    if (list.some(p => p === dir || p.startsWith(dir))) return new TFolder(this, norm);
    return null;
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
    return (this.app._fileList || [])
      .filter(p => p.endsWith('.md'))
      .map(p => new TFile(this, p));
  }
  getAllFiles() {
    return (this.app._fileList || [])
      .filter(p => !p.endsWith('/'))
      .map(p => new TFile(this, p));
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
      theme: vc.theme || vc.color_scheme,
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
    };
    return Object.prototype.hasOwnProperty.call(map, key) ? map[key] : vc[key];
  }
  setConfig(key, value) {
    this._configOverrides ||= Object.create(null);
    this._configOverrides[key] = value;
  }
  getAllLoadedFiles() {
    const root = this.getRoot();
    return [root, ...root.children];
  }
  // Every folder in the vault as TFolder objects with parent links wired.
  // Folders come from the explicit trailing-'/' entries plus the implicit
  // parents of every file path.
  getAllFolders(includeRoot) {
    const list = this.app._fileList || [];
    const folders = new Map(); // path -> TFolder
    const ensureFolder = (path) => {
      const norm = _normVaultRel(path);
      if (folders.has(norm)) return folders.get(norm);
      const f = new TFolder(this, norm || '/');
      folders.set(norm, f);
      return f;
    };
    // A root built here, NOT getRoot(): that one already lists every entry
    // flat, so pushing folders onto it listed top-level folders twice.
    const root = new TFolder(this, '/');
    const files = [];
    for (const entry of list) {
      const isFolder = entry.endsWith('/');
      const parts = _normVaultRel(entry).split('/').filter(Boolean);
      // normalizePath strips the trailing '/', so a folder entry's segments
      // ARE the folder path; a file entry drops its last segment (the name).
      if (!isFolder) {
        files.push({ path: parts.join('/'), dir: parts.slice(0, -1).join('/') });
        parts.pop();
      }
      for (let i = 0; i < parts.length; i++) {
        ensureFolder(parts.slice(0, i + 1).join('/'));
      }
    }
    // Wire parent/children: folders first, then each file under its folder.
    // ensureFolder created every ancestor, so the parent lookup always hits
    // below the top level.
    for (const [path, folder] of folders) {
      const slash = path.lastIndexOf('/');
      const parent = slash >= 0 ? folders.get(path.slice(0, slash)) : root;
      folder.parent = parent || root;
      folder.parent.children.push(folder);
    }
    for (const { path, dir } of files) {
      if (!path) continue;
      const file = new TFile(this, path);
      file.parent = (dir && folders.get(dir)) || root;
      file.parent.children.push(file);
    }
    const out = Array.from(folders.values());
    if (includeRoot) out.unshift(root);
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
    const f = new TFile(this, rel);
    this.trigger('create', f);
    return f;
  }
  async createBinary(path, data, _options) {
    const rel = _normVaultRel(path);
    await api.createAttachment(rel, new Uint8Array(data));
    if (Array.isArray(this.app._fileList) && !this.app._fileList.includes(rel)) {
      this.app._fileList.push(rel);
    }
    const f = new TFile(this, rel);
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
    const folder = new TFolder(this, rel);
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
    await api.writeFile(file.path, data);
    // Our own write is hidden from the watcher, so an open editor would keep
    // the old text and save it back over this one.
    if (typeof _refreshOpenTabsForPath === 'function') await _refreshOpenTabsForPath(file.path);
    if (file.path.endsWith('.md') && typeof this.app.metadataCache?._indexLocal === 'function') {
      this.app.metadataCache._indexLocal(file.path, String(data ?? ''));
    }
    this.trigger('modify', file);
  }
  async modifyBinary(file, data, _options) {
    await api.writeFileBinary(file.path, new Uint8Array(data));
    this.trigger('modify', file);
  }
  async append(file, data, options) {
    const existing = await this.read(file);
    await this.modify(file, existing + data, options);
  }
  async process(file, fn, options) {
    // Start from what the user typed, not the last autosave: the refresh after
    // modify() reloads the editor from this result. note_composer.js loads later.
    if (typeof _saveOpenTabsForPath === 'function') await _saveOpenTabsForPath(file.path);
    const existing = await this.read(file);
    const result = fn(existing);
    await this.modify(file, result, options);
    return result;
  }
  // Programmatic delete matching Obsidian's Vault.delete(file, force) signature;
  // interactive confirmation lives in app.fileManager.promptForDeletion(file).
  async delete(file, permanent) {
    await api.deleteEntry(file.path, permanent ? 'permanent' : 'trash');
    if (typeof _closeTabsForDeletedPath === 'function') _closeTabsForDeletedPath(file.path);
    if (Array.isArray(this.app._fileList)) {
      this.app._fileList = this.app._fileList.filter(p => p !== file.path && !p.startsWith(file.path + '/'));
    }
    this.app.metadataCache?._removeFile?.(file.path);
    this.trigger('delete', file);
  }
  async trash(file, system) {
    await api.deleteEntry(file.path, system ? 'system' : 'trash');
    if (typeof _closeTabsForDeletedPath === 'function') _closeTabsForDeletedPath(file.path);
    if (Array.isArray(this.app._fileList)) {
      this.app._fileList = this.app._fileList.filter(p => p !== file.path && !p.startsWith(file.path + '/'));
    }
    this.app.metadataCache?._removeFile?.(file.path);
    this.trigger('delete', file);
  }
  async rename(file, newPath) {
    const oldPath = file.path;
    const normNew = _normVaultRel(newPath);
    // Re-point open tabs (and hold their saves meanwhile), or the next save
    // writes the old path and recreates the note. file_tree.js loads later.
    if (typeof _renameWithOpenTabs === 'function') {
      await _renameWithOpenTabs(oldPath, normNew, () => api.renameEntry(oldPath, normNew, true));
    } else {
      await api.renameEntry(oldPath, normNew, true);
    }
    file.path = normNew;
    file.name = normNew.split('/').pop() || '';
    const dot = file.name.lastIndexOf('.');
    file.extension = dot === -1 ? '' : file.name.slice(dot + 1);
    file.basename = dot === -1 ? file.name : file.name.slice(0, dot);
    if (Array.isArray(this.app._fileList)) {
      const idx = this.app._fileList.indexOf(oldPath);
      if (idx !== -1) this.app._fileList[idx] = normNew;
      else if (!this.app._fileList.includes(normNew)) this.app._fileList.push(normNew);
    }
    this.trigger('rename', file, oldPath);
  }
  async copy(file, newPath) {
    const data = await this.read(file);
    const target = newPath ? _normVaultRel(newPath) : file.path.replace(/(\.\w+)$/, ' (copy)$1');
    return await this.create(target, data);
  }
  getResourcePath(file) {
    const prefix = this.app._resourceToken || '';
    const path = (file?.path || '').replace(/^\/+/, '');
    if (prefix.includes('://')) {
      return (prefix.endsWith('/') ? prefix : prefix + '/') + path;
    }
    const vaultRoot = this.app._vaultRoot || '';
    return `jasper-vault://${prefix}${vaultRoot}/${path}`;
  }
}

// ── FileSystemAdapter ──────────────────────────────────────────────────

class FileSystemAdapter {
  constructor(app) { this.app = app; }
  getName() { return 'jasper-fs'; }
  getBasePath() { return this.app._vaultRoot || ''; }
  getFilePath(file) { return file?.path || ''; }
  getFullPath(path) {
    const norm = _normVaultRel(path);
    const base = this.getBasePath().replace(/\/+$/, '');
    return base ? (norm ? `${base}/${norm}` : base) : norm;
  }
  getResourcePath(path) {
    return this.app.vault.getResourcePath(new TFile(this.app.vault, _normVaultRel(path)));
  }
  async read(path) { return this.app.vault.read(new TFile(this.app.vault, _normVaultRel(path))); }
  async readBinary(path) { return this.app.vault.readBinary(new TFile(this.app.vault, _normVaultRel(path))); }
  async write(path, data) {
    const norm = _normVaultRel(path);
    const exists = (this.app._fileList || []).includes(norm);
    if (exists) return this.app.vault.modify(new TFile(this.app.vault, norm), data);
    await this.app.vault.create(norm, data);
  }
  async writeBinary(path, data) {
    const norm = _normVaultRel(path);
    const exists = (this.app._fileList || []).includes(norm);
    if (exists) return this.app.vault.modifyBinary(new TFile(this.app.vault, norm), data);
    await this.app.vault.createBinary(norm, data);
  }
  async append(path, data) {
    const norm = _normVaultRel(path);
    const exists = await this.exists(norm);
    if (!exists) return this.write(norm, data);
    const cur = await this.read(norm);
    return this.write(norm, cur + data);
  }
  async mkdir(path) {
    const norm = _normVaultRel(path);
    if (!norm) return;
    await this.app.vault.createFolder(norm);
  }
  async remove(path) {
    await this.app.vault.delete(new TFile(this.app.vault, _normVaultRel(path)), false);
  }
  async rmdir(path, _recursive) {
    await this.app.vault.delete(new TFolder(this.app.vault, _normVaultRel(path)), false);
  }
  async rename(oldPath, newPath) {
    await this.app.vault.rename(new TFile(this.app.vault, _normVaultRel(oldPath)), _normVaultRel(newPath));
  }
  async copy(oldPath, newPath) {
    const data = await this.read(oldPath);
    await this.write(newPath, data);
  }
  async stat(path) {
    const norm = _normVaultRel(path);
    const list = this.app._fileList || [];
    if (list.includes(norm)) {
      const st = this.app.metadataCache?._fileStats?.get(norm);
      return { type: 'file', ctime: st?.ctime || 0, mtime: st?.mtime || 0, size: st?.size || 0 };
    }
    const dir = norm ? norm + '/' : '';
    if (!norm || list.some(p => p === dir || p.startsWith(dir))) {
      return { type: 'folder', ctime: 0, mtime: 0, size: 0 };
    }
    return null;
  }
  async exists(path) {
    const norm = _normVaultRel(path);
    if (!norm) return true;
    const list = this.app._fileList || [];
    const dir = norm + '/';
    if (list.includes(norm) || list.some(p => p === dir || p.startsWith(dir))) return true;
    try { await api.readFile(norm); return true; }
    catch (_) { return false; }
  }
  async list(path) {
    const norm = _normVaultRel(path);
    const prefix = norm ? norm + '/' : '';
    const files = [];
    const folderSet = new Set();
    for (const p of this.app._fileList || []) {
      if (!p.startsWith(prefix)) continue;
      const rest = p.slice(prefix.length);
      if (!rest) continue;
      const slash = rest.indexOf('/');
      if (slash === -1) {
        files.push(p);
      } else {
        folderSet.add(prefix + rest.slice(0, slash));
      }
    }
    return { files, folders: Array.from(folderSet).sort() };
  }
}
