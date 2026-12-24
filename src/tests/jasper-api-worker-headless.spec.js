// Tests for first-class `require('jasper')` / `app.jasper` and the isolated
// Web Worker plugin runtime (`manifest.jasper.runtime === 'worker'`).
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
});

test('require("jasper") and app.jasper enforce safe contracts across net, exec, fs handles, and compress', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const calls = [];
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_fs_pick_file') {
            return { handleId: 'h-ro', name: 'note.txt', kind: 'file', writable: false };
          }
          if (cmd === 'plugin_fs_pick_directory') {
            return { handleId: 'h-dir', name: 'docs', kind: 'dir', writable: true };
          }
          if (cmd === 'plugin_fs_handle_read') {
            return { bytesBase64: btoa('hello file'), text: 'hello file' };
          }
          if (cmd === 'plugin_fs_handle_write') return;
          if (cmd === 'plugin_fs_handle_list') {
            return { entries: [{ name: 'a.md', kind: 'file', size: 1 }], truncated: false };
          }
          if (cmd === 'plugin_fs_handle_revoke') return true;
          if (cmd === 'webviewer_open_external') return true;
          return null;
        },
      },
    };
    const app = new window.__obsidianModule.App();
    window.__pluginApp = app;
    const j = _evalPlugin('module.exports = require("jasper");', 'jasper-probe', '', app);

    let shellRejected = false;
    try { await j.exec.run('git', ['status'], { shell: true }); } catch (e) { shellRejected = e instanceof TypeError; }
    let stringArgsRejected = false;
    try { j.exec.spawn('git', 'status'); } catch (e) { stringArgsRejected = e instanceof TypeError; }

    const fh = await j.fs.pickFile({ title: 'Pick' });
    const text = await fh.readText();
    let roWriteRejected = false;
    try { await fh.writeText('nope'); } catch (_) { roWriteRejected = true; }
    await fh.revoke();

    const dh = await j.fs.pickDirectory({ writable: true });
    const listing = await dh.list();
    await dh.writeText('hi', 'out.txt');

    const gz = await j.compress.gzip('jasper-api-compress');
    const ungz = (await j.compress.gunzip(gz)).toString('utf8');

    let badScheme = false;
    try { await j.shell.openExternal('file:///etc/passwd'); } catch (e) { badScheme = e.code === 'ERR_NOT_SUPPORTED'; }

    return {
      apiVersion: j.apiVersion,
      hasAppJasper: !!app.jasper && app.jasper.apiVersion === '1.0.0',
      shellRejected,
      stringArgsRejected,
      text,
      roWriteRejected,
      listing: listing.entries.map(e => e.name),
      ungz,
      badScheme,
      wroteCmd: calls.some(([c, a]) => c === 'plugin_fs_handle_write' && a.handleId === 'h-dir'),
    };
  });
  expect(r).toEqual({
    apiVersion: '1.0.0',
    hasAppJasper: true,
    shellRejected: true,
    stringArgsRejected: true,
    text: 'hello file',
    roWriteRejected: true,
    listing: ['a.md'],
    ungz: 'jasper-api-compress',
    badScheme: true,
    wroteCmd: true,
  });
});

test('worker-runtime plugin runs isolated without window/document/__TAURI__, attaches host token, and stops on unload', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const calls = [];
    const notices = [];
    window.showToast = (m) => notices.push(m);
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_mint_worker_token') return 'secret-worker-token-1234';
          if (cmd === 'plugin_request_url') {
            return { status: 200, headers: {}, text: '{"ok":true}' };
          }
          if (cmd === 'plugin_fs_pick_file') {
            return { handleId: 'wh-1', name: 'x.txt', kind: 'file', writable: false };
          }
          if (cmd === 'plugin_fs_handle_revoke') return true;
          if (cmd === 'plugin_revoke_worker_token') return;
          if (cmd === 'plugin_exec_stop_plugin') return;
          return null;
        },
      },
    };
    const app = new window.__obsidianModule.App();
    const manifest = {
      id: 'w-probe',
      name: 'Worker Probe',
      jasper: { apiVersion: '1', runtime: 'worker', permissions: { net: ['api.example.com'], exec: [], fs: ['pick-read'] } },
    };
    const code = `
      const jasper = require('jasper');
      module.exports = class WorkerProbe {
        async onload() {
          const env = {
            hasWindow: typeof window !== 'undefined',
            hasDocument: typeof document !== 'undefined',
            hasTauri: typeof __TAURI__ !== 'undefined',
          };
          const resp = await jasper.net.request({ url: 'https://api.example.com/ping' });
          const fh = await jasper.fs.pickFile();
          await fh.revoke();
          let vaultDenied = false;
          try { await jasper.vault.listFiles(); } catch (_) { vaultDenied = true; }
          await jasper.ui.notice(JSON.stringify({ env, ok: resp.json.ok, vaultDenied }));
        }
      };
    `;
    const host = await window.__jasperLaunchWorkerPlugin('w-probe', code, manifest, app);
    const seenNet = calls.find(([c]) => c === 'plugin_request_url');
    const seenRevoke = calls.find(([c]) => c === 'plugin_fs_handle_revoke');
    host.unload();
    const tokenRevoked = calls.some(([c, a]) => c === 'plugin_revoke_worker_token' && a.pluginId === 'w-probe');
    const execStopped = calls.some(([c, a]) => c === 'plugin_exec_stop_plugin' && a.pluginId === 'w-probe');
    return {
      report: JSON.parse(notices[0]),
      netHasToken: seenNet?.[1]?.workerToken === 'secret-worker-token-1234',
      revokeHasToken: seenRevoke?.[1]?.workerToken === 'secret-worker-token-1234',
      tokenRevoked,
      execStopped,
    };
  });
  expect(r).toEqual({
    report: {
      env: { hasWindow: false, hasDocument: false, hasTauri: false },
      ok: true,
      vaultDenied: true,
    },
    netHasToken: true,
    revokeHasToken: true,
    tokenRevoked: true,
    execStopped: true,
  });
});

test('jasper.net.stream takes the options of net.request, and secrets.delete forgets the name', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const listeners = {};
    const sent = [];
    window.listenThisWindow = async (event, cb) => { listeners[event] = cb; return () => {}; };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      if (cmd !== 'plugin_request_url_stream') return null;
      sent.push(args.req);
      const emit = (payload) => listeners['plugin://http-stream']({ payload: { streamId: args.streamId, ...payload } });
      emit({ kind: 'headers', status: 200, headers: {} });
      if (args.req.url.endsWith('/open')) return new Promise(() => {});
      emit({ kind: 'chunk', dataBase64: btoa('hi') });
      emit({ kind: 'end' });
    } } };
    const app = new window.__obsidianModule.App();
    const j = _evalPlugin('module.exports = require("jasper");', 'jasper-stream', '', app);
    const run = (opts) => new Promise((resolve, reject) => {
      let body = '';
      j.net.stream(opts, { onChunk: (c) => { body += c.toString(); }, onEnd: () => resolve(body), onError: reject });
    });
    const body = await run({ url: 'https://api.example.com/v1?q=1', method: 'post', headers: { 'X-A': '1' }, body: { a: 1 } });
    await run({ url: 'https://api.example.com/v2', method: 'PUT', body: new Uint8Array([255, 0]) });
    await run('https://api.example.com/v3');

    // Stopping it oneself is not an error.
    const errors = [];
    await new Promise((resolve) => {
      const h = j.net.stream({ url: 'https://api.example.com/open' }, {
        onHeaders: () => { queueMicrotask(() => { h.abort(); setTimeout(resolve, 20); }); },
        onError: (e) => errors.push(e.message),
      });
    });

    j.secrets.set('tok', 'v');
    j.secrets.set('keep', 'w');
    j.secrets.delete('tok');
    return {
      body,
      errors,
      sent: sent.map((q) => [q.url, q.method, q.headers, q.bodyBytes]),
      secrets: [j.secrets.list(), j.secrets.get('tok')],
    };
  });
  expect(r.body).toBe('hi');
  expect(r.errors).toEqual([]);
  expect(r.sent.slice(0, 3)).toEqual([
    ['https://api.example.com/v1?q=1', 'POST', { 'X-A': '1' }, [...Buffer.from('{"a":1}')]],
    ['https://api.example.com/v2', 'PUT', null, [255, 0]],
    ['https://api.example.com/v3', 'GET', null, null],
  ]);
  expect(r.secrets).toEqual([['keep'], null]);
});

test('a worker plugin command runs in the worker and goes away with the plugin', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const notices = [];
    window.showToast = (m) => notices.push(m);
    window.__TAURI__ = { core: { invoke: async (cmd) => (cmd === 'plugin_mint_worker_token' ? 'tok' : null) } };
    const app = new window.__obsidianModule.App();
    window.registerPluginCommand({ id: 'other:go', name: 'Other', callback: () => notices.push('other') });
    const code = `
      const jasper = require('jasper');
      module.exports = { async onload() {
        await jasper.commands.register({ id: 'go', name: 'Go', callback: () => jasper.ui.notice('ran go') });
        await jasper.commands.register({ id: 'bad', name: 'Bad', callback: () => { throw new Error('x'); } });
      } };
    `;
    const manifest = { id: 'w-cmd', jasper: { runtime: 'worker', permissions: {} } };
    const host = await window.__jasperLaunchWorkerPlugin('w-cmd', code, manifest, app);
    const mine = () => [...window._pluginCommands.keys()].filter((k) => k.startsWith('w-cmd:'));
    const registered = mine();
    const go = window._pluginCommands.get('w-cmd:go');
    window._pluginCommands.get('w-cmd:bad').callback(); // must not break the next one
    go.callback();
    for (let i = 0; i < 100 && !notices.length; i++) await new Promise((res) => setTimeout(res, 10));
    host.unload();
    go.callback();
    const out = { registered, notices, after: mine(), other: window._pluginCommands.has('other:go') };
    window.unregisterPluginCommand('other:go');
    return out;
  });
  expect(r).toEqual({ registered: ['w-cmd:go', 'w-cmd:bad'], notices: ['ran go'], after: [], other: true });
});

test('jasper.net.stream ends with an error when its timeout passes', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const cmds = [];
    window.listenThisWindow = async () => () => {};
    window.__TAURI__ = { core: { invoke: (cmd) => {
      cmds.push(cmd);
      return cmd === 'plugin_request_url_stream' ? new Promise(() => {}) : Promise.resolve(null);
    } } };
    const app = new window.__obsidianModule.App();
    const j = _evalPlugin('module.exports = require("jasper");', 'jasper-timeout', '', app);
    const code = await Promise.race([
      new Promise((res) => j.net.stream({ url: 'https://api.example.com/', timeout: 20 }, { onError: (e) => res(e.code) })),
      new Promise((res) => setTimeout(() => res('hung'), 800)),
    ]);
    return { code, cmds };
  });
  expect(r).toEqual({ code: 'ETIMEDOUT', cmds: ['plugin_request_url_stream', 'plugin_abort_http_stream'] });
});

// Launches a worker plugin whose onunload is `body`. It reports through a
// BroadcastChannel, the one way out left to it while it is being unloaded.
async function unloadWorker(page, body, act = 'await host.unload();') {
  return page.evaluate(async ({ body, act }) => {
    const calls = [];
    const said = [];
    const writes = [];
    window.showToast = (m) => said.push(`toast:${m}`);
    window.__TAURI__ = { core: { invoke: async (cmd) => {
      calls.push(cmd);
      return cmd === 'plugin_mint_worker_token' ? 'tok' : null;
    } } };
    const channel = new BroadcastChannel('w-unload');
    channel.onmessage = (ev) => said.push(ev.data);
    const app = new window.__obsidianModule.App();
    app.vault.adapter.write = async (path) => { writes.push(path); };
    const code = `
      const jasper = require('jasper');
      const say = (m) => new BroadcastChannel('w-unload').postMessage(m);
      const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
      module.exports = { async onload() {}, async onunload() { ${body} } };
    `;
    const manifest = { id: 'w-unload', jasper: { runtime: 'worker', permissions: { fs: ['vault'], exec: ['git'], net: ['a.example'] } } };
    const launch = () => window.__jasperLaunchWorkerPlugin('w-unload', code, manifest, app);
    const host = await launch();
    calls.length = 0;
    const start = performance.now();
    await new Function('host', 'launch', 'calls', 'said', `return (async () => { ${act} })()`)(host, launch, calls, said);
    const took = performance.now() - start;
    await new Promise((r) => setTimeout(r, 100));
    channel.close();
    return { calls, said, writes, took };
  }, { body, act });
}

test('a worker plugin runs onunload, and unload waits for it to finish', async ({ page }) => {
  const r = await unloadWorker(page, `say('start'); await sleep(50); say('end');`,
    'await host.unload(); await host.unload();');
  expect(r.said).toEqual(['start', 'end']); // once, although unloaded twice
  expect(r.took).toBeLessThan(500);
});

test('a worker plugin reaches nothing while it is being unloaded', async ({ page }) => {
  const r = await unloadWorker(page, `
    for (const run of [
      () => jasper.vault.write('late.md', 'x'),
      () => jasper.vault.read('a.md'),
      () => jasper.net.request({ url: 'https://a.example/' }),
      () => jasper.exec.run('git', ['status']),
      () => jasper.fs.pickFile(),
      () => jasper.ui.notice('late'),
    ]) await run().then(() => say('allowed'), (e) => say(e.message));
  `, `const done = host.unload(); said.push('sync:' + calls.join()); await done;`);
  // Revoked before onunload gets to run, not after.
  expect(r.said[0]).toBe('sync:plugin_revoke_worker_token,plugin_exec_stop_plugin');
  expect(r.said.slice(1)).toEqual(Array(6).fill('the plugin is being unloaded'));
  expect(r.writes).toEqual([]);
  expect(r.calls).toEqual(['plugin_revoke_worker_token', 'plugin_exec_stop_plugin']);
});

test('a worker plugin that does not finish is stopped after half a second', async ({ page }) => {
  for (const body of [`say('start'); await sleep(900); say('too late');`, `say('start'); for (;;) {}`]) {
    const r = await unloadWorker(page, body, 'await host.unload(); await new Promise((r) => setTimeout(r, 600));');
    expect(r.said).toEqual(['start']);
    expect(r.took - 600).toBeGreaterThan(450);
    expect(r.took - 600).toBeLessThan(1500);
  }
});

test('a worker plugin whose onunload throws does not hold up the unload', async ({ page }) => {
  const r = await unloadWorker(page, `say('start'); throw new Error('boom');`);
  expect(r.said).toEqual(['start']);
  expect(r.took).toBeLessThan(500);
});

test('unloading all plugins waits for every worker at once', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const order = [];
    const slow = (id) => ({
      _isWorkerHost: true,
      unload: async () => { order.push(id); await new Promise((res) => setTimeout(res, 200)); order.push(`${id} done`); },
    });
    // An ordinary plugin that hands back a promise is not waited for.
    const plain = (id) => ({ unload: () => { order.push(id); return new Promise(() => {}); } });
    _loadedPlugins.set('a', slow('a'));
    _loadedPlugins.set('b', plain('b'));
    _loadedPlugins.set('c', slow('c'));
    await window._unloadAllPlugins(null);
    return order;
  });
  expect(r).toEqual(['c', 'b', 'a', 'c done', 'a done']);
});
