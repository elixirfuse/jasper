/* ═══════════════════════════════════════════════════════
   JASPER UI — obsidian/adapter.js
   Part of the Obsidian API shim: FileSystemAdapter (vault.adapter).
   Loads after files.js (uses TFile, TFolder, _normVaultRel).
   ═══════════════════════════════════════════════════════ */

'use strict';

// Existence, type and stat come from the DISK (get_file_stat), not from
// app._fileList: that list lags external changes until the watcher fires and
// never holds dot-paths, which is where plugins keep their own data
// (configDir, Iconize's `.obsidian/icons`). Every path still goes through the
// backend's resolve_in_vault, so containment is unchanged.
//
// Visible paths are written through app.vault so the tree, open editors and
// the metadata cache stay in step. Dot-paths are written with the raw api.*
// calls: they never belong in the file list or in vault events.

function _isHiddenRel(norm) {
  return norm.split('/').some(seg => seg.startsWith('.'));
}

function _parentRel(norm) {
  const slash = norm.lastIndexOf('/');
  return slash === -1 ? '' : norm.slice(0, slash);
}

// What this adapter's own async calls last saw on disk under a dot-path, so
// the SYNC fs shim (vault_fs_shim.js existsSync/statSync/readdirSync) agrees
// with it. Dot-paths only: visible paths answer from app._fileList, which the
// watcher keeps current, while dot-paths get no watcher events at all. It is a
// record, not the disk: a change made outside this adapter shows up after the
// next async call on that path (stat, exists, list, write, mkdir, remove).
const _DISK_SEEN_MAX = 50000;
const _FOLDER_STAT = Object.freeze({ type: 'folder', ctime: 0, mtime: 0, size: 0 });

// Obsidian's adapter rejects with Node fs errors (`err.code === 'ENOENT'`),
// and plugins test that code. The backend reports a missing path as NotFound,
// or as Io "No such file or directory" when a parent folder is missing.
function _adapterError(err, syscall, fullPath) {
  if (err instanceof Error) return err;
  const code = err && err.code;
  const message = String((err && err.message) || err || '');
  let nodeCode = null;
  if (code === 'NotFound' || (code === 'Io' && /no such file or directory|not found|os error 2\b/i.test(message))) {
    nodeCode = 'ENOENT';
  } else if (code === 'AlreadyExists') {
    nodeCode = 'EEXIST';
  } else if (code === 'Io' && /directory not empty|os error (39|66|145)\b/i.test(message)) {
    nodeCode = 'ENOTEMPTY';
  } else if (code === 'InvalidPath' && /^not a folder\b/.test(message)) {
    nodeCode = 'ENOTDIR';
  }
  if (nodeCode) return _nodeError(nodeCode, _ERRTEXT[nodeCode], syscall, fullPath);
  const e = new Error(message || String(code || 'Unknown error'));
  if (code) e.code = code;
  return e;
}

const _ERRNO = { EPERM: -1, ENOENT: -2, EEXIST: -17, ENOTDIR: -20, EISDIR: -21, ENOTEMPTY: -39 };
const _ERRTEXT = {
  EPERM: 'operation not permitted',
  ENOENT: 'no such file or directory',
  EEXIST: 'file already exists',
  ENOTDIR: 'not a directory',
  EISDIR: 'illegal operation on a directory',
  ENOTEMPTY: 'directory not empty',
};
function _nodeError(code, text, syscall, fullPath) {
  const e = new Error(`${code}: ${text || _ERRTEXT[code]}, ${syscall} '${fullPath}'`);
  e.code = code;
  e.errno = _ERRNO[code];
  e.syscall = syscall;
  e.path = fullPath;
  return e;
}

class FileSystemAdapter {
  constructor(app) {
    this.app = app;
    // path -> { type, ctime, mtime, size } seen on disk, or null (seen missing).
    this._seen = new Map();
    this._queues = new Map();
    this.url = {
      pathToFileURL: (p) => {
        const full = String(p ?? '').replace(/\\/g, '/').replace(/%/g, '%25').replace(/#/g, '%23').replace(/\?/g, '%3F');
        return new URL('file://' + (full.startsWith('/') ? '' : '/') + full);
      },
    };
  }
  // One change at a time per path, in call order. Each one is a check and then
  // a write (append: read, then write), so two started together both created
  // the file (EEXIST) or both read the same text and one was lost. Smart
  // Connections appends its whole event log without awaiting.
  _inOrder(key, fn) {
    const run = (this._queues.get(key) || Promise.resolve()).then(fn);
    const tail = run.catch(() => {}).then(() => {
      if (this._queues.get(key) === tail) this._queues.delete(key);
    });
    this._queues.set(key, tail);
    return run;
  }
  // Record what the disk said about `norm`. A path seen present makes its
  // dot-path ancestors folders; one seen missing takes its subtree with it.
  _remember(norm, st) {
    if (!norm || !_isHiddenRel(norm)) return;
    if (this._seen.size >= _DISK_SEEN_MAX) this._seen.clear();
    // Parent first: turning a parent seen as a file into a folder clears
    // what was recorded under it, which must not include this entry.
    if (st) {
      const parent = _parentRel(norm);
      const known = this._seen.get(parent);
      if (!known || known.type !== 'folder') this._remember(parent, _FOLDER_STAT);
    }
    const prev = this._seen.get(norm);
    if (!st || (prev && prev.type !== st.type)) this._forgetUnder(norm);
    this._seen.set(norm, st ? { ...st } : null);
  }
  _forgetUnder(norm) {
    const prefix = norm + '/';
    for (const k of [...this._seen.keys()]) if (k.startsWith(prefix)) this._seen.delete(k);
  }
  // A full listing also says which children are gone.
  _rememberListing(norm, listing) {
    const prefix = norm ? norm + '/' : '';
    const entries = (listing && listing.entries) || [];
    if (!(listing && listing.truncated)) {
      const names = new Set(entries.map(e => e.name));
      for (const k of [...this._seen.keys()]) {
        if (!k.startsWith(prefix) || k === norm) continue;
        const rest = k.slice(prefix.length);
        if (!rest.includes('/') && !names.has(rest)) this._remember(k, null);
      }
    }
    if (norm && !(this._seen.get(norm) && this._seen.get(norm).type === 'folder')) {
      this._remember(norm, _FOLDER_STAT);
    }
    for (const e of entries) {
      const prev = this._seen.get(prefix + e.name);
      this._remember(prefix + e.name, {
        type: e.kind === 'folder' ? 'folder' : 'file',
        ctime: (prev && prev.ctime) || 0,
        mtime: Number(e.mtime_ms) || 0,
        size: Number(e.size) || 0,
      });
    }
  }
  _rememberWrite(norm, prev, size) {
    const now = Date.now();
    this._remember(norm, { type: 'file', ctime: (prev && prev.ctime) || now, mtime: now, size });
  }
  // For the sync fs shim. A dot-path's stat as last seen; null when seen
  // missing or never seen (a sync call cannot ask the backend).
  _seenStat(path) {
    const norm = _normVaultRel(path);
    if (!norm) return { ..._FOLDER_STAT };
    const st = this._seen.get(norm);
    return st ? { ...st } : null;
  }
  // Names of the children seen under `path` (dot-paths only, so a visible
  // folder gets its dot-children here and the rest from the file list).
  _seenChildren(path) {
    const norm = _normVaultRel(path);
    const prefix = norm ? norm + '/' : '';
    const files = [];
    const folders = [];
    for (const [k, st] of this._seen) {
      if (!st || !k.startsWith(prefix) || k === norm) continue;
      const rest = k.slice(prefix.length);
      if (rest.includes('/')) continue;
      (st.type === 'folder' ? folders : files).push(rest);
    }
    return { files: files.sort(), folders: folders.sort() };
  }
  getName() { return 'jasper-fs'; }
  getBasePath() { return this.app._vaultRoot || ''; }
  get basePath() { return this.getBasePath(); }
  // The file:// URL of a vault path (a TFile is accepted too).
  getFilePath(path) {
    let full = this.getFullPath(typeof path === 'string' ? path : path?.path);
    // Windows roots: C:\Notes and \\server\share.
    if (/^([a-z]:|\\\\)/i.test(full)) full = full.replace(/\\/g, '/');
    const url = full.split('/')
      .map((seg, i) => (i === 0 && /^[a-z]:$/i.test(seg) ? seg : encodeURIComponent(seg))).join('/');
    if (url.startsWith('//')) return 'file:' + url;
    return 'file://' + (url.startsWith('/') ? url : '/' + url);
  }
  getFullPath(path) {
    const norm = _normVaultRel(path);
    const base = this.getBasePath().replace(/\/+$/, '');
    return base ? (norm ? `${base}/${norm}` : base) : norm;
  }
  getResourcePath(path) {
    return this.app.vault.getResourcePath(new TFile(this.app.vault, _normVaultRel(path)));
  }
  // { type: 'file' | 'folder', ctime, mtime, size } from disk, or null when
  // nothing is there. Any other failure (outside the vault, invalid name,
  // permissions) is thrown.
  async _diskStat(norm, syscall = 'stat') {
    if (!norm) return { type: 'folder', ctime: 0, mtime: 0, size: 0 };
    try {
      const st = await api.getFileStat(norm);
      const out = {
        type: st && st.is_dir ? 'folder' : 'file',
        ctime: Number(st && st.ctime_ms) || 0,
        mtime: Number(st && st.mtime_ms) || 0,
        size: Number(st && st.size) || 0,
      };
      this._remember(norm, out);
      return out;
    } catch (err) {
      const e = _adapterError(err, syscall, this.getFullPath(norm));
      if (e.code === 'ENOENT') {
        this._remember(norm, null);
        return null;
      }
      throw e;
    }
  }
  async _wrap(syscall, path, fn) {
    try { return await fn(); }
    catch (err) { throw _adapterError(err, syscall, this.getFullPath(path)); }
  }
  async read(path) {
    const norm = _normVaultRel(path);
    return this._wrap('open', norm, () => api.readFile(norm));
  }
  async readBinary(path) {
    const norm = _normVaultRel(path);
    return this._wrap('open', norm, async () => (await api.readFileBinary(norm)).buffer);
  }
  async write(path, data) {
    const norm = _normVaultRel(path);
    return this._inOrder(norm, () => this._write(norm, data));
  }
  async _write(norm, data) {
    const st = await this._diskStat(norm, 'open');
    if (st && st.type === 'folder') throw _nodeError('EISDIR', 'illegal operation on a directory', 'open', this.getFullPath(norm));
    const vault = this.app.vault;
    return this._wrap('open', norm, async () => {
      if (_isHiddenRel(norm)) {
        if (st) await api.writeFile(norm, data);
        else await api.createNote(norm, data);
        this._rememberWrite(norm, st, new TextEncoder().encode(String(data)).length);
        return;
      }
      if (st) await vault.modify(vault._fileForEvent(norm), data);
      else await vault.create(norm, data);
    });
  }
  async writeBinary(path, data) {
    const norm = _normVaultRel(path);
    return this._inOrder(norm, () => this._writeBinary(norm, data));
  }
  async _writeBinary(norm, data) {
    const st = await this._diskStat(norm, 'open');
    if (st && st.type === 'folder') throw _nodeError('EISDIR', 'illegal operation on a directory', 'open', this.getFullPath(norm));
    const vault = this.app.vault;
    return this._wrap('open', norm, async () => {
      if (_isHiddenRel(norm)) {
        // create_attachment refuses hidden folders (a paste or an import must
        // not land in one), so a new file starts empty, as with text.
        if (!st) await api.createNote(norm, '');
        try {
          await api.writeFileBinary(norm, new Uint8Array(data));
        } catch (err) {
          if (!st) await api.deleteEntry(norm, 'permanent').catch(() => {});
          throw err;
        }
        this._rememberWrite(norm, st, data.byteLength || 0);
        return;
      }
      if (st) await vault.modifyBinary(vault._fileForEvent(norm), data);
      else await vault.createBinary(norm, data);
    });
  }
  async append(path, data) {
    const norm = _normVaultRel(path);
    return this._inOrder(norm, async () => {
      if (!(await this.exists(norm))) return this._write(norm, data);
      const cur = await this.read(norm);
      return this._write(norm, cur + data);
    });
  }
  async appendBinary(path, data) {
    const norm = _normVaultRel(path);
    return this._inOrder(norm, async () => {
      if (!(await this.exists(norm))) return this._writeBinary(norm, data);
      const cur = new Uint8Array(await this.readBinary(norm));
      const add = new Uint8Array(data);
      const both = new Uint8Array(cur.length + add.length);
      both.set(cur);
      both.set(add, cur.length);
      return this._writeBinary(norm, both.buffer);
    });
  }
  // Read, edit, write, with no other adapter change to this path in between.
  // Resolves the text written.
  async process(path, fn, _options) {
    const norm = _normVaultRel(path);
    return this._inOrder(norm, async () => {
      // vault.process also looks after a note that is open with unsaved text.
      const vault = this.app.vault;
      if (!_isHiddenRel(norm)) return this._wrap('open', norm, () => vault.process(vault._fileForEvent(norm), fn));
      const text = fn(await this.read(norm));
      await this._write(norm, text);
      return text;
    });
  }
  // Recursive, like Obsidian's (Node mkdir with { recursive: true }): Iconize
  // creates `.obsidian/icons` in a vault that has no `.obsidian`. Each level
  // is created by the backend's create_folder, so every one is checked
  // against the vault. An existing folder is not an error.
  async mkdir(path) {
    const norm = _normVaultRel(path);
    if (!norm) return;
    // One queue for all folders: two paths can share a missing parent.
    return this._inOrder('/mkdir', () => this._mkdir(norm));
  }
  async _mkdir(norm) {
    const parts = norm.split('/');
    for (let i = 1; i <= parts.length; i++) {
      const sub = parts.slice(0, i).join('/');
      const st = await this._diskStat(sub, 'mkdir');
      if (st && st.type === 'folder') continue;
      if (st) {
        throw _nodeError('EEXIST', 'file already exists', 'mkdir', this.getFullPath(sub));
      }
      await this._wrap('mkdir', sub, () => (_isHiddenRel(sub)
        ? api.createFolder(sub)
        : this.app.vault.createFolder(sub)));
      this._remember(sub, _FOLDER_STAT);
    }
  }
  // Permanent, like Obsidian's adapter (Node unlink / rmdir): plugins use it
  // for their own scratch files and expect them gone, not in .trash.
  // vault.delete still goes to .trash. The backend's delete_entry keeps every
  // containment rule (resolve_in_vault, never the root, never .jasper itself)
  // and records the write first, so the watcher does not echo it.
  async remove(path) {
    const norm = _normVaultRel(path);
    const st = await this._diskStat(norm, 'unlink');
    const full = this.getFullPath(norm);
    if (!st) throw _nodeError('ENOENT', null, 'unlink', full);
    if (st.type === 'folder') throw _nodeError(norm ? 'EISDIR' : 'EPERM', null, 'unlink', full);
    await this._wrap('unlink', norm, () => api.deleteEntry(norm, 'permanent'));
    this._remember(norm, null);
    this._afterRemove(norm, false);
  }
  // Refuses a non-empty folder unless `recursive`, as Obsidian does. The
  // emptiness check is the backend's (remove_dir), not the cached file list.
  async rmdir(path, recursive) {
    const norm = _normVaultRel(path);
    const full = this.getFullPath(norm);
    if (!norm) throw _nodeError('EPERM', null, 'rmdir', full);
    const st = await this._diskStat(norm, 'rmdir');
    if (!st) throw _nodeError('ENOENT', null, 'rmdir', full);
    if (st.type !== 'folder') throw _nodeError('ENOTDIR', null, 'rmdir', full);
    await this._wrap('rmdir', norm, () => api.deleteEntry(norm, recursive ? 'permanent' : 'permanent-empty'));
    this._remember(norm, null);
    this._afterRemove(norm, true);
  }
  // To the vault's .trash folder / the system trash, through the same backend
  // delete as the two above. trashSystem answers false when it could not, and
  // plugins then call trashLocal.
  async trashLocal(path) { await this._trash(_normVaultRel(path), 'trash'); }
  async trashSystem(path) {
    try { await this._trash(_normVaultRel(path), 'system'); return true; } catch (_) { return false; }
  }
  async _trash(norm, mode) {
    const full = this.getFullPath(norm);
    if (!norm) throw _nodeError('EPERM', null, 'unlink', full);
    const st = await this._diskStat(norm, 'unlink');
    if (!st) throw _nodeError('ENOENT', null, 'unlink', full);
    await this._wrap('unlink', norm, () => api.deleteEntry(norm, mode));
    this._remember(norm, null);
    this._afterRemove(norm, st.type === 'folder');
  }
  // Visible paths: drop them from the tree and fire 'delete' like vault.delete.
  _afterRemove(norm, isFolder) {
    if (_isHiddenRel(norm)) return;
    const vault = this.app.vault;
    vault._afterDelete(vault._fileAt(norm) || (isFolder ? new TFolder(vault, norm) : vault._fileForEvent(norm)));
  }
  async rename(oldPath, newPath) {
    const from = _normVaultRel(oldPath);
    const to = _normVaultRel(newPath);
    const vault = this.app.vault;
    await vault.rename(vault.getAbstractFileByPath(from) || new TFile(vault, from), to);
    // The new path is learned on its next stat or list.
    this._remember(from, null);
    this._seen.delete(to);
    this._forgetUnder(to);
  }
  // Overwrites, which fs.copyFile (vault_fs_shim.js) relies on. Text goes the
  // text way, which refreshes an open tab and may create a dot-path; the
  // backend refuses to read anything else as text, so that is copied as bytes.
  async copy(oldPath, newPath) {
    let text;
    try { text = await this.read(oldPath); } catch (_) {
      await this.writeBinary(newPath, await this.readBinary(oldPath));
      return;
    }
    await this.write(newPath, text);
  }
  async stat(path) {
    return this._diskStat(_normVaultRel(path));
  }
  async exists(path, _sensitive) {
    return (await this._diskStat(_normVaultRel(path))) !== null;
  }
  // ONE folder from disk (list_dir), dot-folders included, as Obsidian's
  // { files, folders } of vault-relative paths. A missing folder rejects with
  // ENOENT and a file with ENOTDIR, like Node's readdir underneath Obsidian's.
  // The backend reads at most 10,000 entries per folder.
  async list(path) {
    const norm = _normVaultRel(path);
    let listing;
    try {
      listing = await api.listDir(norm);
    } catch (err) {
      const e = _adapterError(err, 'scandir', this.getFullPath(norm));
      if (e.code === 'ENOENT') this._remember(norm, null);
      throw e;
    }
    this._rememberListing(norm, listing);
    const prefix = norm ? norm + '/' : '';
    const files = [];
    const folders = [];
    for (const e of (listing && listing.entries) || []) {
      (e.kind === 'folder' ? folders : files).push(prefix + e.name);
    }
    return { files, folders };
  }
}
