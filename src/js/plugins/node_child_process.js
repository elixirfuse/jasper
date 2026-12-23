/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/node_child_process.js
   Capability-gated Node `child_process` shim backed by Rust's
   `plugin_exec_spawn` / `plugin_exec_write_stdin` / `plugin_exec_kill`.
   Every execution passes Rust path validation, outside-vault check,
   env allowlisting, and native user consent dialog (Level 3 / Level 4).
   Sync methods and fork() throw ERR_NOT_SUPPORTED.
   Exposes window.__jasperNodeChildProcessFor(pluginId).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const DEFAULT_MAX_BUFFER = 10 * 1024 * 1024;
  const _activeProcs = new Map();
  let _execListenerReady = null;
  // A fast program's events arrive before the reply that names its id, so
  // while a spawn is in flight events for unknown ids are held.
  let _spawnsPending = 0;
  const _earlyEvents = new Map();

  function _spawnSettled() {
    if (--_spawnsPending === 0) _earlyEvents.clear();
  }

  function _getBuffer() {
    return window.__jasperNodePolyfills?.Buffer || Uint8Array;
  }

  function _b64ToBuffer(b64) {
    const Buf = _getBuffer();
    if (!b64) return Buf.alloc ? Buf.alloc(0) : new Uint8Array(0);
    if (Buf.from) return Buf.from(b64, 'base64');
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function _bytesToB64(bytes) {
    if (!bytes || bytes.length === 0) return '';
    const Buf = _getBuffer();
    if (Buf.from) return Buf.from(bytes).toString('base64');
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  function _notSupported(name) {
    return () => {
      const err = new Error(`[plugins] child_process.${name} is not supported in Jasper; use async spawn or execFile`);
      err.code = 'ERR_NOT_SUPPORTED';
      throw err;
    };
  }

  function _ensureExecListener() {
    if (_execListenerReady) return _execListenerReady;
    const listen = typeof window.listenThisWindow === 'function'
      ? window.listenThisWindow
      : window.__TAURI__?.event?.listen;
    if (typeof listen !== 'function') return Promise.resolve();
    _execListenerReady = listen('plugin://exec-event', (ev) => {
      const p = ev && ev.payload;
      if (!p || !p.procId) return;
      const proc = _activeProcs.get(p.procId);
      if (proc) proc._handleEvent(p);
      else if (_spawnsPending > 0) {
        if (!_earlyEvents.has(p.procId)) _earlyEvents.set(p.procId, []);
        _earlyEvents.get(p.procId).push(p);
      }
    }).catch((err) => {
      _execListenerReady = null;
      console.warn('[plugins] exec event listener failed:', err);
    });
    return _execListenerReady;
  }

  function _isWindows() {
    return typeof navigator !== 'undefined' && /Win/i.test(navigator.platform || '');
  }

  function _normalizeEnv(env) {
    if (!env || typeof env !== 'object') return null;
    const out = {};
    for (const [k, v] of Object.entries(env)) {
      if (v !== undefined && v !== null) out[k] = String(v);
    }
    return Object.keys(out).length ? out : null;
  }

  function _buildForPlugin(pluginId) {
    const EventEmitter = window.__jasperNodeEvents;
    const { Readable, Writable } = window.__jasperNodeStream;

    class ChildProcess extends EventEmitter {
      constructor() {
        super();
        this.stdout = new Readable();
        this.stderr = new Readable();
        this.stdin = new Writable({
          write: (chunk, enc, cb) => {
            this._sendStdin(chunk, enc, false).then(() => cb(), err => cb(err));
          },
          final: (cb) => {
            this._sendStdin(null, 'utf8', true).then(() => cb(), err => cb(err));
          },
          // Also after a failed write: the program must see the end of its input.
          destroy: (err, cb) => {
            this._sendStdin(null, 'utf8', true).catch(() => {});
            cb(err);
          },
        });
        this.pid = undefined;
        this.killed = false;
        this.exitCode = null;
        this.signalCode = null;
        this._procId = null;
        this._ready = null;
        this._closed = false;
        this._pendingKill = false;
      }

      async _sendStdin(chunk, enc, close) {
        if (this._ready) await this._ready;
        if (!this._procId || !window.__TAURI__?.core?.invoke) return;
        const Buf = _getBuffer();
        let dataBase64 = null;
        if (chunk !== null && chunk !== undefined) {
          const bytes = chunk instanceof Uint8Array
            ? chunk
            : (Buf.from ? Buf.from(String(chunk), enc || 'utf8') : new TextEncoder().encode(String(chunk)));
          dataBase64 = _bytesToB64(bytes);
        }
        await window.__TAURI__.core.invoke('plugin_exec_write_stdin', {
          procId: this._procId,
          dataBase64,
          close: !!close,
        });
      }

      _handleEvent(ev) {
        if (ev.kind === 'stdout') {
          this.stdout.push(_b64ToBuffer(ev.dataBase64));
        } else if (ev.kind === 'stderr') {
          this.stderr.push(_b64ToBuffer(ev.dataBase64));
        } else if (ev.kind === 'error') {
          this.emit('error', new Error(ev.message || 'process error'));
        } else if (ev.kind === 'exit') {
          if (this._closed) return;
          this._closed = true;
          this.exitCode = ev.code !== undefined ? ev.code : null;
          this.signalCode = ev.signal || null;
          if (ev.timedOut) this.killed = true; // as Node does for `timeout`
          _activeProcs.delete(this._procId);
          this.stdout.push(null);
          this.stderr.push(null);
          // Let Readable's queued microtask data events flush before exit/close.
          queueMicrotask(() => {
            this.emit('exit', this.exitCode, this.signalCode);
            this.emit('close', this.exitCode, this.signalCode);
          });
        }
      }

      kill() {
        this.killed = true;
        if (this._procId && window.__TAURI__?.core?.invoke) {
          window.__TAURI__.core.invoke('plugin_exec_kill', { procId: this._procId }).catch(() => {});
        } else {
          this._pendingKill = true;
        }
        return true;
      }

      ref() { return this; }
      unref() { return this; }
    }

    function spawn(command, argsOrOpts, maybeOpts) {
      const hasArgs = Array.isArray(argsOrOpts);
      const opts = (hasArgs ? maybeOpts : argsOrOpts) || {};
      const shell = !!opts.shell;
      let program = String(command || '');
      let args = hasArgs ? argsOrOpts.map(String) : [];
      if (shell) {
        // As in Node: the shell gets the whole line as one argument.
        args = [_isWindows() ? '/C' : '-c', [program, ...args].join(' ')];
        program = _isWindows() ? 'cmd.exe' : '/bin/sh';
      }
      const child = new ChildProcess();

      if (!window.__TAURI__?.core?.invoke) {
        queueMicrotask(() => {
          const err = new Error(`[plugins] ${pluginId}: child_process requires the Jasper desktop backend`);
          err.code = 'ERR_NOT_SUPPORTED';
          child.emit('error', err);
          child.emit('close', null, null);
        });
        return child;
      }

      const req = {
        program,
        args,
        cwd: typeof opts.cwd === 'string' ? opts.cwd : null,
        env: _normalizeEnv(opts.env),
        shell,
        timeoutMs: typeof opts.timeout === 'number' && opts.timeout > 0 ? opts.timeout : null,
      };

      child._ready = (async () => {
        await _ensureExecListener();
        _spawnsPending++;
        try {
          const res = await window.__TAURI__.core.invoke('plugin_exec_spawn', {
            pluginId,
            req,
          });
          child._procId = res.procId;
          child.pid = res.pid;
          _activeProcs.set(res.procId, child);
          child.emit('spawn');
          for (const ev of _earlyEvents.get(res.procId) || []) child._handleEvent(ev);
          _earlyEvents.delete(res.procId);
        } finally {
          _spawnSettled();
        }
        if (child._pendingKill) child.kill();
      })().catch((err) => {
        const out = err instanceof Error ? err : new Error(err?.message || String(err));
        child.emit('error', out);
        if (!child._closed) {
          child._closed = true;
          child.stdout.push(null);
          child.stderr.push(null);
          child.emit('close', null, null);
        }
      });

      return child;
    }

    function _collectExec(child, opts, cb) {
      const maxBuffer = typeof opts?.maxBuffer === 'number' ? opts.maxBuffer : DEFAULT_MAX_BUFFER;
      const encoding = opts?.encoding === 'buffer' ? null : (opts?.encoding || 'utf8');
      const Buf = _getBuffer();
      const outChunks = [];
      const errChunks = [];
      let outLen = 0;
      let errLen = 0;
      let settled = false;
      let spawnErr = null;

      const finish = (err) => {
        if (settled) return;
        settled = true;
        if (typeof cb !== 'function') return;
        const outBuf = Buf.concat ? Buf.concat(outChunks, outLen) : outChunks[0] || new Uint8Array(0);
        const errBuf = Buf.concat ? Buf.concat(errChunks, errLen) : errChunks[0] || new Uint8Array(0);
        const stdout = encoding ? (outBuf.toString ? outBuf.toString(encoding) : new TextDecoder().decode(outBuf)) : outBuf;
        const stderr = encoding ? (errBuf.toString ? errBuf.toString(encoding) : new TextDecoder().decode(errBuf)) : errBuf;
        cb(err || null, stdout, stderr);
      };

      const checkCap = (add, isErr) => {
        if (isErr) errLen += add; else outLen += add;
        if (outLen > maxBuffer || errLen > maxBuffer) {
          child.kill();
          const e = new RangeError('stdout/stderr maxBuffer length exceeded');
          e.code = 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER';
          finish(e);
          return false;
        }
        return true;
      };

      child.stdout.on('data', (c) => { if (checkCap(c.length, false)) outChunks.push(c); });
      child.stderr.on('data', (c) => { if (checkCap(c.length, true)) errChunks.push(c); });
      child.on('error', (err) => { spawnErr = err; });
      child.on('close', (code, signal) => {
        if (spawnErr) finish(spawnErr);
        // No exit code means a signal ended it: that is not success.
        else if (code !== 0) {
          const e = new Error(code === null
            ? `Command was killed${signal ? ` (${signal})` : ''}`
            : `Command failed with exit code ${code}`);
          e.code = code;
          e.signal = signal || null;
          e.killed = child.killed;
          finish(e);
        } else {
          finish(null);
        }
      });
      return child;
    }

    function execFile(file, argsOrOptsOrCb, optsOrCb, maybeCb) {
      let args = [], opts = {}, cb;
      if (Array.isArray(argsOrOptsOrCb)) {
        args = argsOrOptsOrCb;
        if (typeof optsOrCb === 'function') cb = optsOrCb;
        else { opts = optsOrCb || {}; cb = maybeCb; }
      } else if (typeof argsOrOptsOrCb === 'function') {
        cb = argsOrOptsOrCb;
      } else {
        opts = argsOrOptsOrCb || {};
        cb = optsOrCb;
      }
      const child = spawn(file, args, { ...opts, shell: false });
      return _collectExec(child, opts, cb);
    }

    function exec(command, optsOrCb, maybeCb) {
      const opts = typeof optsOrCb === 'function' ? {} : (optsOrCb || {});
      const cb = typeof optsOrCb === 'function' ? optsOrCb : maybeCb;
      const child = spawn(command, { ...opts, shell: true });
      return _collectExec(child, opts, cb);
    }

    // util.promisify(exec) resolves { stdout, stderr }, not the first value.
    for (const run of [exec, execFile]) {
      Object.defineProperty(run, Symbol.for('nodejs.util.promisify.custom'), {
        value: (...args) => {
          let child;
          const promise = new Promise((resolve, reject) => {
            child = run(...args, (err, stdout, stderr) => {
              if (err) reject(Object.assign(err, { stdout, stderr }));
              else resolve({ stdout, stderr });
            });
          });
          promise.child = child;
          return promise;
        },
      });
    }

    return Object.freeze({
      ChildProcess,
      spawn,
      execFile,
      exec,
      spawnSync: _notSupported('spawnSync'),
      execSync: _notSupported('execSync'),
      execFileSync: _notSupported('execFileSync'),
      fork: _notSupported('fork'),
    });
  }

  window.__jasperNodeChildProcessFor = _buildForPlugin;
})();
