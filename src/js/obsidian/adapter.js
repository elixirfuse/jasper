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
  // { type: 'file' | 'folder', ctime, mtime, size } from disk, or null when
  // nothing is there. Any other failure (outside the vault, invalid name,
  // permissions) is thrown.
  async _diskStat(norm, syscall = 'stat') {
    if (!norm) return { type: 'folder', ctime: 0, mtime: 0, size: 0 };
    try {
      const st = await api.getFileStat(norm);
      return {
        type: st && st.is_dir ? 'folder' : 'file',
        ctime: Number(st && st.ctime_ms) || 0,
        mtime: Number(st && st.mtime_ms) || 0,
        size: Number(st && st.size) || 0,
      };
    } catch (err) {
      const e = _adapterError(err, syscall, this.getFullPath(norm));
      if (e.code === 'ENOENT') return null;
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
    const st = await this._diskStat(norm, 'open');
    if (st && st.type === 'folder') throw _nodeError('EISDIR', 'illegal operation on a directory', 'open', this.getFullPath(norm));
    const vault = this.app.vault;
    return this._wrap('open', norm, async () => {
      if (_isHiddenRel(norm)) {
        if (st) await api.writeFile(norm, data);
        else await api.createNote(norm, data);
        return;
      }
      if (st) await vault.modify(vault._fileForEvent(norm), data);
      else await vault.create(norm, data);
    });
  }
  async writeBinary(path, data) {
    const norm = _normVaultRel(path);
    const st = await this._diskStat(norm, 'open');
    if (st && st.type === 'folder') throw _nodeError('EISDIR', 'illegal operation on a directory', 'open', this.getFullPath(norm));
    const vault = this.app.vault;
    return this._wrap('open', norm, async () => {
      if (_isHiddenRel(norm)) {
        if (st) await api.writeFileBinary(norm, new Uint8Array(data));
        else await api.createAttachment(norm, new Uint8Array(data));
        return;
      }
      if (st) await vault.modifyBinary(vault._fileForEvent(norm), data);
      else await vault.createBinary(norm, data);
    });
  }
  async append(path, data) {
    const norm = _normVaultRel(path);
    if (!(await this.exists(norm))) return this.write(norm, data);
    const cur = await this.read(norm);
    return this.write(norm, cur + data);
  }
  // Recursive, like Obsidian's (Node mkdir with { recursive: true }): Iconize
  // creates `.obsidian/icons` in a vault that has no `.obsidian`. Each level
  // is created by the backend's create_folder, so every one is checked
  // against the vault. An existing folder is not an error.
  async mkdir(path) {
    const norm = _normVaultRel(path);
    if (!norm) return;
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
    this._afterRemove(norm, true);
  }
  // Visible paths: drop them from the tree and fire 'delete' like vault.delete.
  _afterRemove(norm, isFolder) {
    if (_isHiddenRel(norm)) return;
    const vault = this.app.vault;
    vault._afterDelete(vault._fileAt(norm) || (isFolder ? new TFolder(vault, norm) : vault._fileForEvent(norm)));
  }
  async rename(oldPath, newPath) {
    const from = _normVaultRel(oldPath);
    const vault = this.app.vault;
    await vault.rename(vault.getAbstractFileByPath(from) || new TFile(vault, from), _normVaultRel(newPath));
  }
  async copy(oldPath, newPath) {
    const data = await this.read(oldPath);
    await this.write(newPath, data);
  }
  async stat(path) {
    return this._diskStat(_normVaultRel(path));
  }
  async exists(path, _sensitive) {
    return (await this._diskStat(_normVaultRel(path))) !== null;
  }
  // Lists from the tree, so a dot-path folder lists as empty: no backend
  // command lists a directory yet (see the vault-files hand-over notes).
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
