/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/jasper_api.js
   First-class Jasper-native plugin API (`require('jasper')` & `app.jasper`).
   Provides clean async, capability-oriented primitives backed by Rust:
   - net: request() / stream() (GateResolver, local prompts, AbortSignal)
   - exec: run() / spawn() (argv-array only, NO shell string, Level 3/4 gate)
   - fs: pickFile() / pickDirectory() (opaque, revocable native-picker handles)
   - compress: gzip / gunzip / deflate / inflate (bounded Web CompressionStream)
   - shell: openExternal() (http/https only via Rust nav_policy)
   - clipboard: readText / writeText
   - secrets: get / set / delete / list (vault-scoped OS keychain)
   - vault: getActiveFile / listFiles / read / write
   Exposes window.__jasperApiFor(pluginId, app, manifest).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _toBytes(data) {
    const Buf = _getBuffer();
    if (typeof data === 'string') return new TextEncoder().encode(data);
    if (data instanceof Uint8Array) return data;
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    return Buf.from ? Buf.from(String(data ?? ''), 'utf8') : new TextEncoder().encode(String(data ?? ''));
  }

  function _bytesToB64(bytes) {
    if (!bytes || bytes.length === 0) return '';
    const Buf = _getBuffer();
    if (Buf.from) return Buf.from(bytes).toString('base64');
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  function _b64ToBytes(b64) {
    if (!b64) return new Uint8Array(0);
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function _makeHandleWrapper(desc, workerToken) {
    const invoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, workerToken ? { ...args, workerToken } : args);
    const base = {
      id: desc.handleId,
      name: desc.name,
      kind: desc.kind,
      writable: !!desc.writable,
      async readBytes(relPath) {
        const res = await invoke('plugin_fs_handle_read', { handleId: desc.handleId, relPath: relPath || null });
        return _b64ToBytes(res.bytesBase64);
      },
      async readText(relPath) {
        const res = await invoke('plugin_fs_handle_read', { handleId: desc.handleId, relPath: relPath || null });
        return res.text;
      },
      async writeBytes(data, relPath) {
        if (!desc.writable) throw new Error('File handle is read-only');
        await invoke('plugin_fs_handle_write', {
          handleId: desc.handleId,
          relPath: relPath || null,
          bytesBase64: _bytesToB64(_toBytes(data)),
        });
      },
      async writeText(text, relPath) {
        await base.writeBytes(String(text ?? ''), relPath);
      },
      async revoke() {
        return invoke('plugin_fs_handle_revoke', { handleId: desc.handleId });
      },
    };
    if (desc.kind === 'dir') {
      base.list = async (relPath) => invoke('plugin_fs_handle_list', {
        handleId: desc.handleId,
        relPath: relPath || null,
      });
    }
    return Object.freeze(base);
  }

  function _createJasperApi(pluginId, app, manifest) {
    const runtime = manifest?.jasper?.runtime === 'worker' ? 'worker' : 'webview';

    const net = Object.freeze({
      async request(opts) {
        const fn = typeof window._requestUrlAs === 'function' ? window._requestUrlAs : null;
        if (!fn) throw new Error('jasper.net.request is unavailable');
        return fn(pluginId, opts);
      },
      stream(opts, handlers = {}) {
        const httpMod = window.__jasperNodeHttpFor?.(pluginId, 'https:');
        if (!httpMod) throw new Error('jasper.net.stream is unavailable');
        // The caller stopped it: the error Node raises then is no news to them.
        let stopped = false;
        const onError = (err) => {
          if (!stopped && typeof handlers.onError === 'function') handlers.onError(err);
        };
        const onResponse = (res) => {
          if (typeof handlers.onHeaders === 'function') handlers.onHeaders(res.statusCode, res.headers);
          res.on('data', (chunk) => { if (typeof handlers.onChunk === 'function') handlers.onChunk(chunk); });
          res.on('end', () => { if (typeof handlers.onEnd === 'function') handlers.onEnd(); });
          res.on('error', onError);
        };
        // Same options as request(): `url`, not Node's hostname/path pieces.
        let req;
        if (opts && typeof opts === 'object' && opts.url) {
          const headers = { ...(opts.headers || {}) };
          if (opts.contentType && !Object.keys(headers).some((k) => k.toLowerCase() === 'content-type')) {
            headers['Content-Type'] = opts.contentType;
          }
          req = httpMod.request(opts.url, { method: opts.method, headers, timeout: opts.timeout }, onResponse);
        } else {
          req = httpMod.request(typeof opts === 'string' ? opts : { ...opts }, onResponse);
        }
        req.on('error', onError);
        // Node only reports a timeout; here nobody else can act on it.
        req.on('timeout', () => {
          req.destroy(Object.assign(new Error('request timed out'), { code: 'ETIMEDOUT' }));
        });
        const abort = () => { stopped = true; req.abort(); };
        if (opts && opts.signal) {
          if (opts.signal.aborted) abort();
          else opts.signal.addEventListener('abort', abort, { once: true });
        }
        if (opts && opts.body !== undefined && opts.body !== null) {
          const raw = typeof opts.body === 'string' || opts.body instanceof ArrayBuffer || ArrayBuffer.isView(opts.body);
          req.write(raw ? opts.body : JSON.stringify(opts.body));
        }
        req.end();
        return { abort };
      },
    });

    const exec = Object.freeze({
      spawn(program, args = [], opts = {}) {
        if (typeof program !== 'string' || !program.trim()) {
          throw new TypeError('jasper.exec.spawn: program must be a non-empty string');
        }
        if (!Array.isArray(args)) {
          throw new TypeError('jasper.exec.spawn: args must be an array of strings (no shell string allowed)');
        }
        if (opts && opts.shell) {
          throw new TypeError('jasper.exec.spawn: shell mode is forbidden in jasper.exec; pass an argv array');
        }
        const cp = window.__jasperNodeChildProcessFor?.(pluginId);
        if (!cp) throw new Error('jasper.exec is unavailable');
        const child = cp.spawn(program, args.map(String), {
          cwd: opts?.cwd,
          env: opts?.env,
          timeout: opts?.timeoutMs,
          shell: false,
        });
        if (opts && opts.signal) {
          if (opts.signal.aborted) child.kill();
          else opts.signal.addEventListener('abort', () => child.kill(), { once: true });
        }
        return child;
      },
      async run(program, args = [], opts = {}) {
        if (opts && opts.shell) {
          throw new TypeError('jasper.exec.run: shell mode is forbidden in jasper.exec; pass an argv array');
        }
        if (!Array.isArray(args)) {
          throw new TypeError('jasper.exec.run: args must be an array of strings');
        }
        return new Promise((resolve, reject) => {
          const child = exec.spawn(program, args, opts);
          const outChunks = [];
          const errChunks = [];
          let spawnErr = null;
          child.stdout.on('data', (c) => outChunks.push(c));
          child.stderr.on('data', (c) => errChunks.push(c));
          child.on('error', (err) => { spawnErr = err; });
          child.on('close', (code, signal) => {
            if (spawnErr) { reject(spawnErr); return; }
            const dec = new TextDecoder();
            const Buf = _getBuffer();
            const outBuf = Buf.concat ? Buf.concat(outChunks) : new Uint8Array(0);
            const errBuf = Buf.concat ? Buf.concat(errChunks) : new Uint8Array(0);
            resolve({
              code,
              signal: signal || null, // `code` is null when a signal ended it
              stdout: dec.decode(outBuf),
              stderr: dec.decode(errBuf),
              stdoutBytes: outBuf,
              stderrBytes: errBuf,
            });
          });
          if (opts && opts.stdin !== undefined && opts.stdin !== null) {
            child.stdin.write(opts.stdin);
          }
          child.stdin.end();
        });
      },
    });

    const fs = Object.freeze({
      async pickFile(opts = {}) {
        if (!window.__TAURI__?.core?.invoke) {
          throw new Error('jasper.fs.pickFile requires the Jasper desktop backend');
        }
        const desc = await window.__TAURI__.core.invoke('plugin_fs_pick_file', {
          pluginId,
          title: opts.title || null,
          writable: !!opts.writable,
        });
        return desc ? _makeHandleWrapper(desc, null) : null;
      },
      async pickDirectory(opts = {}) {
        if (!window.__TAURI__?.core?.invoke) {
          throw new Error('jasper.fs.pickDirectory requires the Jasper desktop backend');
        }
        const desc = await window.__TAURI__.core.invoke('plugin_fs_pick_directory', {
          pluginId,
          title: opts.title || null,
          writable: !!opts.writable,
        });
        return desc ? _makeHandleWrapper(desc, null) : null;
      },
    });

    const compress = Object.freeze({
      gzip: (data, opts) => window.__jasperNodeZlib._runPromise('gzip', true, data, opts),
      gunzip: (data, opts) => window.__jasperNodeZlib._runPromise('gzip', false, data, opts),
      deflate: (data, opts) => window.__jasperNodeZlib._runPromise('deflate', true, data, opts),
      inflate: (data, opts) => window.__jasperNodeZlib._runPromise('deflate', false, data, opts),
    });

    const shell = Object.freeze({
      async openExternal(url) {
        const el = window.__jasperSafeElectron?.(pluginId);
        if (!el) throw new Error('jasper.shell.openExternal is unavailable');
        return el.shell.openExternal(url);
      },
    });

    const clipboard = Object.freeze({
      readText: () => window.__jasperSafeElectron?.(pluginId).clipboard.readText(),
      writeText: (text) => window.__jasperSafeElectron?.(pluginId).clipboard.writeText(text),
    });

    const secrets = Object.freeze({
      get: (id) => app?.secretStorage?.getSecret?.(id) ?? null,
      set: (id, value) => app?.secretStorage?.setSecret?.(id, value),
      delete: (id) => app?.secretStorage?.deleteSecret?.(id),
      list: () => app?.secretStorage?.listSecrets?.() ?? [],
    });

    const vault = Object.freeze({
      getActiveFile: () => app?.workspace?.getActiveFile?.() || null,
      listFiles: () => (app?.vault?.getFiles?.() || []).map((f) => f.path),
      read: (path) => app?.vault?.adapter?.read?.(path),
      write: (path, content) => app?.vault?.adapter?.write?.(path, String(content ?? '')),
    });

    return Object.freeze({
      apiVersion: '1.0.0',
      pluginId: pluginId || null,
      runtime,
      net,
      exec,
      fs,
      compress,
      shell,
      clipboard,
      secrets,
      vault,
    });
  }

  window.__jasperApiFor = _createJasperApi;
})();
