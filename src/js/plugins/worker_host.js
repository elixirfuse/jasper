/* ═══════════════════════════════════════════════════════
   JASPER UI — plugins/worker_host.js
   Isolated Web Worker host for Jasper-native plugins declaring
   `manifest.jasper.runtime === "worker"`.

   Security model:
   - The plugin executes inside a dedicated blob: Web Worker with NO window,
     NO document, NO DOM, and NO window.__TAURI__.
   - The unforgeable `workerToken` minted by Rust (`plugin_mint_worker_token`)
     stays ONLY on the host side — it is never sent into the Worker.
   - Every privileged RPC call is validated against an allowlist and forwarded
     to Rust with `workerToken`, so Rust enforces the manifest's declared
     permissions as a hard default-deny ceiling.
   - Unloading revokes the token, stops its procs and refuses every further RPC
     at once. Only then does onunload() run, for UNLOAD_GRACE_MS at most, and
     the Worker is terminated. The order matters: on a vault switch, a write
     still accepted here could land in the next vault.
   Exposes window.__jasperLaunchWorkerPlugin(id, code, manifest, app).
   ═══════════════════════════════════════════════════════ */

'use strict';

(function () {
  const WORKER_ALLOWED_RPCS = new Set([
    'net.request',
    'exec.run',
    'fs.pickFile',
    'fs.pickDirectory',
    'fs.read',
    'fs.write',
    'fs.list',
    'fs.revoke',
    'vault.listFiles',
    'vault.read',
    'vault.write',
    'ui.notice',
    'commands.register',
  ]);

  // How long onunload() may take. Closing a vault or quitting waits for it.
  const UNLOAD_GRACE_MS = 500;

  function _b64ToBytes(b64) {
    if (!b64) return new Uint8Array(0);
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
    return out;
  }

  function _bytesToB64(bytes) {
    let bin = '';
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin);
  }

  // Self-contained Worker bootstrap: zero window, zero document, zero __TAURI__.
  // In a function of its own, so its strict mode and names stay out of the
  // plugin's code, which follows it in the same script.
  const WORKER_BOOTSTRAP = `(function () {
'use strict';
const _pending = new Map();
let _seq = 0;
let _pluginInstance = null;
const _commands = new Map(); // command id -> its callback, which cannot leave the worker

function _rpc(method, params) {
  return new Promise((resolve, reject) => {
    const id = ++_seq;
    _pending.set(id, { resolve, reject });
    self.postMessage({ kind: 'rpc', id, method, params });
  });
}

function _makeHandle(desc) {
  return Object.freeze({
    id: desc.handleId,
    name: desc.name,
    kind: desc.kind,
    writable: !!desc.writable,
    readText: (rel) => _rpc('fs.read', { handleId: desc.handleId, relPath: rel || null }).then(r => r.text),
    readBytes: (rel) => _rpc('fs.read', { handleId: desc.handleId, relPath: rel || null }).then(r => {
      const bin = atob(r.bytesBase64 || '');
      const out = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
      return out;
    }),
    writeText: (text, rel) => _rpc('fs.write', { handleId: desc.handleId, relPath: rel || null, text: String(text ?? '') }),
    list: (rel) => _rpc('fs.list', { handleId: desc.handleId, relPath: rel || null }),
    revoke: () => _rpc('fs.revoke', { handleId: desc.handleId }),
  });
}

function _jasperApi(pluginId) {
  return Object.freeze({
    apiVersion: '1.0.0',
    pluginId,
    runtime: 'worker',
    net: Object.freeze({
      request: (opts) => _rpc('net.request', opts),
    }),
    exec: Object.freeze({
      run: (program, args = [], opts = {}) => {
        if (opts && opts.shell) return Promise.reject(new TypeError('shell mode is forbidden in jasper.exec'));
        if (!Array.isArray(args)) return Promise.reject(new TypeError('args must be an array'));
        return _rpc('exec.run', { program, args, cwd: opts?.cwd || null, env: opts?.env || null, timeoutMs: opts?.timeoutMs || null });
      },
    }),
    fs: Object.freeze({
      pickFile: (opts = {}) => _rpc('fs.pickFile', opts).then(d => d ? _makeHandle(d) : null),
      pickDirectory: (opts = {}) => _rpc('fs.pickDirectory', opts).then(d => d ? _makeHandle(d) : null),
    }),
    vault: Object.freeze({
      listFiles: () => _rpc('vault.listFiles', {}),
      read: (path) => _rpc('vault.read', { path }),
      write: (path, content) => _rpc('vault.write', { path, content: String(content ?? '') }),
    }),
    ui: Object.freeze({
      notice: (message) => _rpc('ui.notice', { message: String(message ?? '') }),
    }),
    commands: Object.freeze({
      register: (cmd) => {
        const id = String(cmd?.id || '');
        if (typeof cmd?.callback === 'function') _commands.set(id, cmd.callback);
        return _rpc('commands.register', { id, name: String(cmd?.name || '') });
      },
    }),
  });
}

self.onmessage = async (ev) => {
  const msg = ev.data;
  if (!msg || typeof msg !== 'object') return;
  if (msg.kind === 'rpc-reply') {
    const p = _pending.get(msg.id);
    if (!p) return;
    _pending.delete(msg.id);
    if (msg.ok) p.resolve(msg.value);
    else p.reject(new Error(msg.error || 'RPC failed'));
    return;
  }
  if (msg.kind === 'boot') {
    try {
      const api = _jasperApi(msg.pluginId);
      const module = { exports: {} };
      const exports = module.exports;
      const req = (name) => {
        if (name === 'jasper') return api;
        throw new Error('module "' + name + '" is not available in worker runtime');
      };
      const raw = self.__jasperPluginMain.call(module.exports, module, exports, req);
      const exported = (raw && typeof raw === 'object' && raw.default) ? raw.default : raw;
      if (typeof exported === 'function') {
        _pluginInstance = new exported(api, msg.manifest);
      } else if (exported && typeof exported.onload === 'function') {
        _pluginInstance = exported;
      } else {
        throw new Error('worker plugin must export a class or object with onload()');
      }
      if (typeof _pluginInstance.onload === 'function') {
        await _pluginInstance.onload(api, msg.manifest);
      }
      self.postMessage({ kind: 'boot-ok' });
    } catch (err) {
      self.postMessage({ kind: 'boot-err', error: String(err && err.message || err) });
    }
    return;
  }
  if (msg.kind === 'run-command') {
    try {
      const run = _commands.get(msg.id);
      if (run) await run();
    } catch (err) {
      console.error('worker plugin command failed:', msg.id, err);
    }
    return;
  }
  if (msg.kind === 'unload') {
    try {
      if (_pluginInstance && typeof _pluginInstance.onunload === 'function') {
        await _pluginInstance.onunload();
      }
    } catch (err) {
      console.error('worker plugin onunload failed:', err);
    } finally {
      self.postMessage({ kind: 'unloaded' });
    }
  }
};
})();
`;

  // The code is part of the Worker's script: a Worker has the page's CSP, so
  // eval in it would need 'unsafe-eval'. A syntax error reaches worker.onerror.
  const _workerSource = (code) => [
    WORKER_BOOTSTRAP,
    'self.__jasperPluginMain = function (module, exports, require) {\n', code, '\nreturn module.exports;\n};\n',
  ];

  function _execWithToken(pluginId, workerToken, params) {
    return new Promise((resolve, reject) => {
      if (!window.__TAURI__?.core?.invoke) {
        reject(new Error('exec requires the Jasper desktop backend'));
        return;
      }
      const outChunks = [];
      const errChunks = [];
      let procId = null;
      let unlisten = null;
      const listen = typeof window.listenThisWindow === 'function'
        ? window.listenThisWindow
        : window.__TAURI__?.event?.listen;

      const finish = (err, code = null, signal = null) => {
        if (typeof unlisten === 'function') { try { unlisten(); } catch (_) {} unlisten = null; }
        if (err) { reject(err); return; }
        const dec = new TextDecoder();
        const merge = (list) => {
          const len = list.reduce((s, a) => s + a.length, 0);
          const out = new Uint8Array(len);
          let off = 0;
          for (const a of list) { out.set(a, off); off += a.length; }
          return out;
        };
        resolve({ code, signal, stdout: dec.decode(merge(outChunks)), stderr: dec.decode(merge(errChunks)) });
      };

      // Events can arrive before the spawn reply names our id: hold them.
      let early = [];
      const onEvent = (p) => {
        if (p.procId !== procId) return;
        if (p.kind === 'stdout') outChunks.push(_b64ToBytes(p.dataBase64));
        else if (p.kind === 'stderr') errChunks.push(_b64ToBytes(p.dataBase64));
        else if (p.kind === 'error') finish(new Error(p.message || 'process error'));
        else if (p.kind === 'exit') finish(null, p.code, p.signal);
      };
      Promise.resolve(listen ? listen('plugin://exec-event', (ev) => {
        const p = ev && ev.payload;
        if (!p) return;
        if (early) early.push(p);
        else onEvent(p);
      }) : null)
        .then((u) => {
          unlisten = u;
          return window.__TAURI__.core.invoke('plugin_exec_spawn', {
            pluginId,
            workerToken: workerToken || null,
            req: {
              program: String(params.program || ''),
              args: Array.isArray(params.args) ? params.args.map(String) : [],
              cwd: params.cwd || null,
              env: params.env || null,
              shell: false,
              timeoutMs: params.timeoutMs || null,
            },
          });
        })
        .then((res) => {
          procId = res.procId;
          const held = early;
          early = null;
          held.forEach(onEvent);
        })
        .catch((err) => finish(err instanceof Error ? err : new Error(err?.message || String(err))));
    });
  }

  function _hasVaultPermission(manifest) {
    const fsPerms = manifest?.jasper?.permissions?.fs;
    return Array.isArray(fsPerms) && fsPerms.some((p) => String(p).trim().toLowerCase() === 'vault');
  }

  async function _dispatchRpc(id, workerToken, manifest, app, method, params, registerCommand) {
    if (!WORKER_ALLOWED_RPCS.has(method)) {
      throw new Error(`RPC method "${method}" is not permitted`);
    }
    const tauriInvoke = (cmd, args) => window.__TAURI__.core.invoke(cmd, workerToken ? { ...args, workerToken } : args);
    if (method === 'net.request') {
      if (window.__TAURI__?.core?.invoke) {
        const req = typeof params === 'string' ? { url: params } : (params || {});
        const res = await tauriInvoke('plugin_request_url', {
          pluginId: id,
          req: {
            url: req.url,
            method: (req.method || 'GET').toUpperCase(),
            headers: req.headers || null,
            body: typeof req.body === 'string' ? req.body : (req.body != null ? JSON.stringify(req.body) : null),
            bodyBytes: null,
          },
        });
        let json = null;
        try { json = JSON.parse(res.text); } catch (_) {}
        return { status: res.status, headers: res.headers, text: res.text, json };
      }
      if (typeof window._requestUrlAs === 'function') {
        const r = await window._requestUrlAs(id, params);
        return { status: r.status, headers: r.headers, text: r.text, json: r.json };
      }
      throw new Error('net.request unavailable');
    }
    if (method === 'exec.run') return _execWithToken(id, workerToken, params);
    if (method === 'fs.pickFile') {
      return tauriInvoke('plugin_fs_pick_file', { pluginId: id, title: params?.title || null, writable: !!params?.writable });
    }
    if (method === 'fs.pickDirectory') {
      return tauriInvoke('plugin_fs_pick_directory', { pluginId: id, title: params?.title || null, writable: !!params?.writable });
    }
    if (method === 'fs.read') {
      return tauriInvoke('plugin_fs_handle_read', { handleId: params.handleId, relPath: params.relPath || null });
    }
    if (method === 'fs.write') {
      const b64 = _bytesToB64(new TextEncoder().encode(String(params.text ?? '')));
      return tauriInvoke('plugin_fs_handle_write', { handleId: params.handleId, relPath: params.relPath || null, bytesBase64: b64 });
    }
    if (method === 'fs.list') {
      return tauriInvoke('plugin_fs_handle_list', { handleId: params.handleId, relPath: params.relPath || null });
    }
    if (method === 'fs.revoke') {
      return tauriInvoke('plugin_fs_handle_revoke', { handleId: params.handleId });
    }
    if (method === 'vault.listFiles' || method === 'vault.read' || method === 'vault.write') {
      if (!_hasVaultPermission(manifest)) {
        throw new Error('vault access is outside this worker plugin\'s declared fs permissions');
      }
      if (method === 'vault.listFiles') return (app?.vault?.getFiles?.() || []).map((f) => f.path);
      if (method === 'vault.read') return app?.vault?.adapter?.read?.(String(params.path || ''));
      return app?.vault?.adapter?.write?.(String(params.path || ''), String(params.content ?? ''));
    }
    if (method === 'ui.notice') {
      if (typeof showToast === 'function') showToast(String(params.message || ''));
      return true;
    }
    if (method === 'commands.register') {
      if (params?.id && params?.name) registerCommand(String(params.id), String(params.name));
      return true;
    }
    throw new Error(`Unhandled RPC: ${method}`);
  }

  async function _launchWorkerPlugin(id, code, manifest, app) {
    let workerToken = null;
    if (window.__TAURI__?.core?.invoke) {
      workerToken = await window.__TAURI__.core.invoke('plugin_mint_worker_token', { pluginId: id });
    }
    const blob = new Blob(_workerSource(code), { type: 'application/javascript' });
    const url = URL.createObjectURL(blob);
    const worker = new Worker(url);
    URL.revokeObjectURL(url);

    let disposed = false;
    // The host prefix keeps a worker from replacing another plugin's command.
    const commandIds = new Set();
    const registerCommand = (cmdId, name) => {
      if (disposed || typeof window.registerPluginCommand !== 'function') return;
      const fullId = `${id}:${cmdId}`;
      commandIds.add(fullId);
      window.registerPluginCommand({
        id: fullId,
        name: `${id}: ${name}`,
        callback: () => { if (!disposed) worker.postMessage({ kind: 'run-command', id: cmdId }); },
      });
    };
    // Takes away everything the plugin can reach. The Worker itself still runs.
    const cutOff = () => {
      disposed = true;
      for (const fullId of commandIds) window.unregisterPluginCommand?.(fullId);
      if (window.__TAURI__?.core?.invoke) {
        window.__TAURI__.core.invoke('plugin_revoke_worker_token', { pluginId: id }).catch(() => {});
        window.__TAURI__.core.invoke('plugin_exec_stop_plugin', { pluginId: id }).catch(() => {});
      }
    };
    let onUnloaded = () => {};

    const bootPromise = new Promise((resolve, reject) => {
      worker.onmessage = async (ev) => {
        const msg = ev.data;
        if (!msg || typeof msg !== 'object') return;
        if (msg.kind === 'boot-ok') { resolve(); return; }
        if (msg.kind === 'boot-err') { reject(new Error(msg.error || 'worker boot failed')); return; }
        if (msg.kind === 'unloaded') { onUnloaded(); return; }
        if (msg.kind === 'rpc') {
          const refuseIfUnloading = () => {
            if (disposed) throw new Error('the plugin is being unloaded');
          };
          try {
            refuseIfUnloading();
            const value = await _dispatchRpc(id, workerToken, manifest, app, msg.method, msg.params, registerCommand);
            refuseIfUnloading(); // asked for before the unload, answered after it
            worker.postMessage({ kind: 'rpc-reply', id: msg.id, ok: true, value });
          } catch (err) {
            worker.postMessage({ kind: 'rpc-reply', id: msg.id, ok: false, error: String(err?.message || err) });
          }
        }
      };
      worker.onerror = (ev) => {
        reject(new Error(ev?.message || 'worker error'));
      };
    });

    worker.postMessage({ kind: 'boot', pluginId: id, manifest });
    try {
      await bootPromise;
    } catch (err) {
      worker.terminate();
      cutOff();
      throw err;
    }

    return {
      _loaded: true,
      _isWorkerHost: true,
      manifest,
      load: async () => {},
      // Resolves once the Worker is gone.
      async unload() {
        if (!this._loaded) return;
        this._loaded = false;
        cutOff();
        await new Promise((resolve) => {
          onUnloaded = resolve;
          setTimeout(resolve, UNLOAD_GRACE_MS);
          worker.postMessage({ kind: 'unload' });
        });
        worker.terminate();
      },
    };
  }

  window.__jasperLaunchWorkerPlugin = _launchWorkerPlugin;
})();
