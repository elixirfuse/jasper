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
  }
}

class TFolder extends TAbstractFile {
  constructor(vault, path) {
    super(vault, path);
    this.children = [];
  }
  isRoot() { return this.path === '' || this.path === '/'; }
}

// ── Vault ──────────────────────────────────────────────────────────────

class Vault extends Events {
  constructor(app) {
    super();
    this.app = app;
  }
  getName() {
    return this.app.vaultName || '';
  }
  getRoot() {
    const root = new TFolder(this, '/');
    root.children = (this.app._fileList || []).map(p => {
      if (p.endsWith('/')) {
        const f = new TFolder(this, p);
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
    const list = this.app._fileList || [];
    if (list.includes(path)) return new TFile(this, path);
    const dir = path.endsWith('/') ? path : path + '/';
    if (list.some(p => p.startsWith(dir))) return new TFolder(this, path);
    return null;
  }
  getFileByPath(path) {
    const list = this.app._fileList || [];
    if (list.includes(path)) return new TFile(this, path);
    return null;
  }
  getFolderByPath(path) {
    const dir = path.endsWith('/') ? path : path + '/';
    const list = this.app._fileList || [];
    if (list.some(p => p.startsWith(dir))) return new TFolder(this, path);
    return null;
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
  // NOTE: every Vault mutation routes through the `api.*` wrappers
  // (api_io.js) — NOT raw invokeApi. Two parallel invoke surfaces (the shim
  // calling invoke('rename_file', ...) while the real wrapper calls
  // invoke('rename_entry', ...)) is how the original shim ended up calling
  // non-existent commands (rename_file, delete_trash, read_binary,
  // write_binary) and sending wrong arg names (content vs contents). Routing
  // through api.* gives one source of truth for command names and arg shapes.
  // The `options.mtime` param is intentionally dropped: the api wrappers
  // don't accept it, and birthtime/mtime is handled separately on the backend
  // (EH-0011's set_modified path). Passing it through here would re-introduce
  // the arg-shape divergence the wrapper consolidation fixed.
  async create(path, data, options) {
    await api.createNote(path, data);
    return new TFile(this, path);
  }
  async createBinary(path, data, options) {
    // Raw IPC body (not a JSON int-array) — api.createAttachment sends the
    // bytes as a raw body + percent-encoded rel header, avoiding the ~4×
    // serialization blowup Array.from(bytes) would impose on a multi-MB write.
    await api.createAttachment(path, new Uint8Array(data));
    return new TFile(this, path);
  }
  async createFolder(path) {
    await api.createFolder(path);
    const dir = path.endsWith('/') ? path : path + '/';
    return new TFolder(this, dir);
  }
  async read(file) {
    return await api.readFile(file.path);
  }
  async readBinary(file) {
    const bytes = await api.readFileBinary(file.path);
    return bytes.buffer;
  }
  cachedRead(file) { return this.read(file); }
  async modify(file, data, options) {
    await api.writeFile(file.path, data);
  }
  async modifyBinary(file, data, options) {
    await api.writeFileBinary(file.path, new Uint8Array(data));
  }
  async append(file, data, options) {
    const existing = await this.read(file);
    await this.modify(file, existing + data, options);
  }
  async process(file, fn, options) {
    const existing = await this.read(file);
    const result = fn(existing);
    await this.modify(file, result, options);
    return result;
  }
  async delete(file, permanent) {
    await api.deleteEntry(file.path, permanent ? 'permanent' : 'trash');
  }
  async trash(file, system) {
    await api.deleteEntry(file.path, system ? 'system' : 'trash');
  }
  async rename(file, newPath) {
    await api.renameEntry(file.path, newPath, true);
  }
  async copy(file) {
    const data = await this.read(file);
    const newPath = file.path.replace(/(\.\w+)$/, ' (copy)$1');
    return await this.create(newPath, data);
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
  getFilePath(file, internal) { return file?.path || ''; }
  getFullPath(path) { return path; }
  getResourcePath(path) { return path; }
  async read(path) { return this.app.vault.read(new TFile(this.app.vault, path)); }
  async readBinary(path) { return this.app.vault.readBinary(new TFile(this.app.vault, path)); }
  async write(path, data) { return this.app.vault.modify(new TFile(this.app.vault, path), data); }
  async exists(path) {
    try { await this.app.vault.read(new TFile(this.app.vault, path)); return true; }
    catch (_) { return false; }
  }
  async list(path) {
    const dir = path.endsWith('/') ? path : path + '/';
    const all = (this.app._fileList || []).filter(p => p.startsWith(dir));
    return { files: all.filter(p => !p.endsWith('/')), folders: [] };
  }
}
