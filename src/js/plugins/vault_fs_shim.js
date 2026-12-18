/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/vault_fs_shim.js
   Tier 3 strictly vault-scoped `fs` / `fs/promises` shim.
   Any path outside the open vault root throws EACCES.
   Sync file I/O (readFileSync/writeFileSync) throws ENOTSUP.
   ═══════════════════════════════════════════════════════ */

'use strict';

window._createVaultFsShim = function _createVaultFsShim(app) {
  function _eacces(p) {
    const err = new Error(`EACCES: path outside vault is not permitted in Jasper: ${p}`);
    err.code = 'EACCES';
    return err;
  }

  function _enoent(p) {
    const err = new Error(`ENOENT: no such file or directory: ${p}`);
    err.code = 'ENOENT';
    return err;
  }

  function _enotsup(op) {
    const err = new Error(`ENOTSUP: synchronous ${op} is not supported in Jasper; use async fs.promises or app.vault`);
    err.code = 'ENOTSUP';
    return err;
  }

  function _resolveVaultRel(rawPath) {
    if (typeof rawPath !== 'string' || !rawPath || rawPath.includes('\0')) {
      throw _eacces(rawPath);
    }
    const norm = rawPath.replace(/\\/g, '/');
    const base = (app?._vaultRoot || '').replace(/\\/g, '/').replace(/\/+$/, '');
    let rel;
    if (base && (norm === base || norm.startsWith(base + '/'))) {
      rel = norm.slice(base.length).replace(/^\/+/, '');
    } else if (norm.startsWith('/') || /^[a-zA-Z]:/.test(norm)) {
      throw _eacces(rawPath);
    } else {
      rel = norm.replace(/^\/+/, '');
    }
    const segs = rel.split('/');
    for (const s of segs) {
      if (s === '..' || s.includes(':')) throw _eacces(rawPath);
    }
    const clean = segs.filter(s => s && s !== '.').join('/');
    return clean;
  }

  // The vault adapter; `_isHiddenRel` is its global (obsidian/adapter.js
  // loads before this file).
  function _adapter() {
    return app?.vault?.adapter;
  }

  function _makeStat(st) {
    const isDir = st.type === 'folder';
    return {
      size: st.size || 0,
      mtimeMs: st.mtime || 0,
      ctimeMs: st.ctime || 0,
      birthtimeMs: st.ctime || 0,
      mtime: new Date(st.mtime || 0),
      ctime: new Date(st.ctime || 0),
      birthtime: new Date(st.ctime || 0),
      isFile: () => !isDir,
      isDirectory: () => isDir,
      isSymbolicLink: () => false,
    };
  }

  function _direntName(p, prefix) {
    return p.slice(prefix.length).replace(/\/+$/, '');
  }

  const promises = {
    constants: _FS_CONSTANTS,
    async readFile(p, opts) {
      const rel = _resolveVaultRel(p);
      const enc = typeof opts === 'string' ? opts : opts?.encoding;
      if (enc) return await app.vault.adapter.read(rel);
      const buf = await app.vault.adapter.readBinary(rel);
      const Buf = window.__jasperNodePolyfills?.Buffer || Uint8Array;
      return Buf.from ? Buf.from(buf) : new Uint8Array(buf);
    },
    async writeFile(p, data) {
      const rel = _resolveVaultRel(p);
      if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) {
        await app.vault.adapter.writeBinary(rel, data);
      } else {
        await app.vault.adapter.write(rel, String(data ?? ''));
      }
    },
    async appendFile(p, data) {
      const rel = _resolveVaultRel(p);
      await app.vault.adapter.append(rel, String(data ?? ''));
    },
    async stat(p) {
      const rel = _resolveVaultRel(p);
      const st = await app.vault.adapter.stat(rel);
      if (!st) throw _enoent(p);
      return _makeStat(st);
    },
    async lstat(p) {
      return await promises.stat(p);
    },
    async readdir(p, opts) {
      const rel = _resolveVaultRel(p);
      const listed = await app.vault.adapter.list(rel);
      const prefix = rel ? rel + '/' : '';
      const entries = [];
      for (const f of listed.files) {
        const name = _direntName(f, prefix);
        entries.push(opts?.withFileTypes ? { name, isFile: () => true, isDirectory: () => false } : name);
      }
      for (const d of listed.folders) {
        const name = _direntName(d, prefix);
        entries.push(opts?.withFileTypes ? { name, isFile: () => false, isDirectory: () => true } : name);
      }
      return entries;
    },
    async mkdir(p, _opts) {
      const rel = _resolveVaultRel(p);
      if (rel) await app.vault.adapter.mkdir(rel);
    },
    async unlink(p) {
      const rel = _resolveVaultRel(p);
      await app.vault.adapter.remove(rel);
    },
    async rm(p, _opts) {
      const rel = _resolveVaultRel(p);
      await app.vault.adapter.remove(rel);
    },
    async rmdir(p, opts) {
      const rel = _resolveVaultRel(p);
      await app.vault.adapter.rmdir(rel, !!opts?.recursive);
    },
    async rename(oldP, newP) {
      await app.vault.adapter.rename(_resolveVaultRel(oldP), _resolveVaultRel(newP));
    },
    async copyFile(src, dst) {
      await app.vault.adapter.copy(_resolveVaultRel(src), _resolveVaultRel(dst));
    },
    async access(p) {
      const rel = _resolveVaultRel(p);
      if (!(await app.vault.adapter.exists(rel))) throw _enoent(p);
    },
  };

  function _cb(promise, cb) {
    if (typeof cb !== 'function') return;
    promise.then(val => cb(null, val), err => cb(err));
  }

  return {
    promises,
    readFile(p, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      const opts = typeof optsOrCb === 'function' ? undefined : optsOrCb;
      _cb(promises.readFile(p, opts), callback);
    },
    writeFile(p, data, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      _cb(promises.writeFile(p, data), callback);
    },
    appendFile(p, data, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      _cb(promises.appendFile(p, data), callback);
    },
    stat(p, cb) { _cb(promises.stat(p), cb); },
    lstat(p, cb) { _cb(promises.lstat(p), cb); },
    readdir(p, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      const opts = typeof optsOrCb === 'function' ? undefined : optsOrCb;
      _cb(promises.readdir(p, opts), callback);
    },
    mkdir(p, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      _cb(promises.mkdir(p), callback);
    },
    unlink(p, cb) { _cb(promises.unlink(p), cb); },
    rm(p, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      _cb(promises.rm(p), callback);
    },
    rmdir(p, optsOrCb, cb) {
      const callback = typeof optsOrCb === 'function' ? optsOrCb : cb;
      _cb(promises.rmdir(p), callback);
    },
    rename(o, n, cb) { _cb(promises.rename(o, n), cb); },
    copyFile(s, d, cb) { _cb(promises.copyFile(s, d), cb); },
    access(p, modeOrCb, cb) {
      const callback = typeof modeOrCb === 'function' ? modeOrCb : cb;
      _cb(promises.access(p), callback);
    },
    exists(p, cb) {
      promises.access(p).then(() => cb?.(true), () => cb?.(false));
    },
    // The sync calls cannot ask the backend, so they answer from what is
    // already known, on the same side the async adapter answers from:
    // - visible paths: app._fileList (the vault tree; the watcher keeps it
    //   current, so an outside change lags by one watcher batch);
    // - dot-paths (plugin data under .jasper/...): what the adapter's own
    //   async calls last saw on disk (adapter._seenStat / _seenChildren).
    //   A dot-path no async call has touched yet reads as missing: call
    //   fs.promises.stat / readdir (or the adapter) on it first.
    // Never throws, like Node's: a path outside the vault does not exist here
    // (Copilot probes for a CLI under the home folder and died on EACCES).
    existsSync(p) {
      let rel;
      try { rel = _resolveVaultRel(p); } catch (_) { return false; }
      if (!rel) return true;
      if (_isHiddenRel(rel)) return !!_adapter()?._seenStat?.(rel);
      const list = app._fileList || [];
      const dir = rel + '/';
      return list.includes(rel) || list.some(x => x === dir || x.startsWith(dir));
    },
    statSync(p) {
      const rel = _resolveVaultRel(p);
      if (rel && _isHiddenRel(rel)) {
        const st = _adapter()?._seenStat?.(rel);
        if (!st) throw _enoent(p);
        return _makeStat(st);
      }
      const list = app._fileList || [];
      if (list.includes(rel)) {
        const st = app.metadataCache?._fileStats?.get(rel);
        return _makeStat({ type: 'file', ctime: st?.ctime || 0, mtime: st?.mtime || 0, size: st?.size || 0 });
      }
      const dir = rel ? rel + '/' : '';
      if (!rel || list.some(x => x === dir || x.startsWith(dir))) {
        return _makeStat({ type: 'folder', ctime: 0, mtime: 0, size: 0 });
      }
      throw _enoent(p);
    },
    lstatSync(p) { return this.statSync(p); },
    readdirSync(p, opts) {
      const rel = _resolveVaultRel(p);
      if (!this.existsSync(p)) throw _enoent(p);
      const prefix = rel ? rel + '/' : '';
      const files = new Set();
      const folders = new Set();
      if (!_isHiddenRel(rel)) {
        for (const f of app._fileList || []) {
          if (!f.startsWith(prefix)) continue;
          const rest = f.slice(prefix.length);
          if (!rest) continue;
          const slash = rest.indexOf('/');
          if (slash === -1) files.add(rest);
          else folders.add(rest.slice(0, slash));
        }
      }
      // Dot-children seen by the adapter (all children, under a dot-folder).
      const seen = _adapter()?._seenChildren?.(rel);
      for (const name of seen?.files || []) files.add(name);
      for (const name of seen?.folders || []) folders.add(name);
      const out = [];
      for (const name of files) {
        out.push(opts?.withFileTypes ? { name, isFile: () => true, isDirectory: () => false } : name);
      }
      for (const name of folders) {
        out.push(opts?.withFileTypes ? { name, isFile: () => false, isDirectory: () => true } : name);
      }
      return out;
    },
    readFileSync() { throw _enotsup('readFileSync'); },
    writeFileSync() { throw _enotsup('writeFileSync'); },
    // Node's numeric flags (Linux values). Plain numbers: bundles read them
    // at load (Copilot: `fs.constants.O_RDONLY`); no call here takes flags.
    constants: _FS_CONSTANTS,
  };
};

const _FS_CONSTANTS = Object.freeze({
  F_OK: 0, R_OK: 4, W_OK: 2, X_OK: 1,
  O_RDONLY: 0, O_WRONLY: 1, O_RDWR: 2, O_CREAT: 64, O_EXCL: 128,
  O_NOCTTY: 256, O_TRUNC: 512, O_APPEND: 1024, O_DIRECTORY: 65536,
  O_NOFOLLOW: 131072, O_SYNC: 1052672, O_DSYNC: 4096, O_NONBLOCK: 2048,
  S_IFMT: 61440, S_IFREG: 32768, S_IFDIR: 16384, S_IFLNK: 40960,
  COPYFILE_EXCL: 1, COPYFILE_FICLONE: 2, COPYFILE_FICLONE_FORCE: 4,
  UV_FS_O_FILEMAP: 0,
});
