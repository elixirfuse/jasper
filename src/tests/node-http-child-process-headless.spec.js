// Tests for client-only `http`/`https`, capability-gated `child_process`,
// and narrow safe `electron` shims.
const { test, expect } = require('@playwright/test');

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
});

test('http/https stream responses through Rust proxy and refuse servers', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const listeners = {};
    const calls = [];
    window.listenThisWindow = async (event, cb) => {
      listeners[event] = cb;
      return () => { delete listeners[event]; };
    };
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_request_url_stream') {
            const emit = (payload) => listeners['plugin://http-stream']?.({ payload: { streamId: args.streamId, ...payload } });
            queueMicrotask(() => {
              emit({ kind: 'headers', status: 200, headers: { 'x-test': 'ok' } });
              emit({ kind: 'chunk', dataBase64: btoa('hello ') });
              emit({ kind: 'chunk', dataBase64: btoa('stream') });
              emit({ kind: 'end' });
            });
            return;
          }
          if (cmd === 'plugin_abort_http_stream') return true;
        },
      },
    };

    const http = _evalPlugin('module.exports = require("http");', 'http-probe', '', null);
    const https = _evalPlugin('module.exports = require("https");', 'http-probe', '', null);

    let serverCode = 'none';
    try { http.createServer(() => {}); } catch (e) { serverCode = e.code; }

    const result = await new Promise((resolve, reject) => {
      https.get('https://api.example.com/stream', (res) => {
        let body = '';
        res.on('data', (c) => { body += c.toString('utf8'); });
        res.on('end', () => resolve({ status: res.statusCode, header: res.headers['x-test'], body }));
        res.on('error', reject);
      }).on('error', reject);
    });

    const req = calls.find(([c]) => c === 'plugin_request_url_stream');
    return {
      serverCode,
      result,
      pluginId: req?.[1]?.pluginId,
      url: req?.[1]?.req?.url,
    };
  });
  expect(r.serverCode).toBe('ERR_NOT_SUPPORTED');
  expect(r.result).toEqual({ status: 200, header: 'ok', body: 'hello stream' });
  expect(r.pluginId).toBe('http-probe');
  expect(r.url).toBe('https://api.example.com/stream');
});

test('child_process enforces shell flag distinction, streams stdio, kills, and refuses sync APIs', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const listeners = {};
    const calls = [];
    window.listenThisWindow = async (event, cb) => {
      listeners[event] = cb;
      return () => { delete listeners[event]; };
    };
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          calls.push([cmd, args]);
          if (cmd === 'plugin_exec_spawn') {
            const procId = 'px-test-' + calls.length;
            const emit = (payload) => listeners['plugin://exec-event']?.({ payload: { procId, ...payload } });
            setTimeout(() => {
              emit({ kind: 'stdout', dataBase64: btoa('out:' + args.req.program) });
              emit({ kind: 'stderr', dataBase64: btoa('err') });
              emit({ kind: 'exit', code: 0 });
            }, 10);
            return { procId, pid: 1234 };
          }
          if (cmd === 'plugin_exec_write_stdin') return;
          if (cmd === 'plugin_exec_kill') return true;
        },
      },
    };

    const cp = _evalPlugin('module.exports = require("child_process");', 'git-probe', '', null);
    const syncCodes = {};
    for (const name of ['spawnSync', 'execSync', 'execFileSync', 'fork']) {
      try { cp[name]('git'); syncCodes[name] = 'ran'; } catch (e) { syncCodes[name] = e.code; }
    }

    const ef = await new Promise((res, rej) => {
      cp.execFile('git', ['status'], (err, stdout, stderr) => err ? rej(err) : res({ stdout, stderr }));
    });
    const ex = await new Promise((res, rej) => {
      cp.exec('echo hi', (err, stdout, stderr) => err ? rej(err) : res({ stdout, stderr }));
    });

    const spawns = calls.filter(([c]) => c === 'plugin_exec_spawn').map(([, a]) => ({
      pluginId: a.pluginId,
      program: a.req.program,
      shell: a.req.shell,
    }));

    return { syncCodes, ef, ex, spawns };
  });
  for (const [k, v] of Object.entries(r.syncCodes)) expect(v, k).toBe('ERR_NOT_SUPPORTED');
  expect(r.ef).toEqual({ stdout: 'out:git', stderr: 'err' });
  expect(r.ex.stderr).toBe('err');
  expect(r.spawns[0]).toEqual({ pluginId: 'git-probe', program: 'git', shell: false });
  expect(r.spawns[1].shell).toBe(true);
});

test('electron exposes narrow http(s)-only shell.openExternal and omits remote/app/dialog', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const opened = [];
    window.__TAURI__ = {
      core: {
        invoke: async (cmd, args) => {
          if (cmd === 'webviewer_open_external') { opened.push(args.url); return true; }
          throw new Error('unexpected cmd ' + cmd);
        },
      },
    };
    const el = _evalPlugin('module.exports = require("electron");', 'el-probe', '', null);
    await el.shell.openExternal('https://example.com/docs');

    const bad = {};
    for (const u of ['file:///etc/passwd', 'javascript:alert(1)', 'obsidian://open']) {
      try { await el.shell.openExternal(u); bad[u] = 'ran'; } catch (e) { bad[u] = e.code; }
    }
    let openPathCode = 'none';
    try { await el.shell.openPath('/etc/passwd'); } catch (e) { openPathCode = e.code; }
    let ipcCode = 'none';
    try { el.ipcRenderer.sendSync('cli'); } catch (e) { ipcCode = e.code; }

    return {
      opened,
      bad,
      openPathCode,
      ipcCode,
      hasRemote: el.remote !== undefined,
      hasWebFrame: el.webFrame !== undefined,
      hasApp: el.app !== undefined,
      hasDialog: el.dialog !== undefined,
    };
  });
  expect(r.opened).toEqual(['https://example.com/docs']);
  for (const [k, v] of Object.entries(r.bad)) expect(v, k).toBe('ERR_NOT_SUPPORTED');
  expect(r.openPathCode).toBe('ERR_NOT_SUPPORTED');
  expect(r.ipcCode).toBe('ERR_NOT_SUPPORTED');
  expect(r.hasRemote).toBe(false);
  expect(r.hasWebFrame).toBe(false);
  expect(r.hasApp).toBe(false);
  expect(r.hasDialog).toBe(false);
});

// Rust starts reading output before the spawn command's reply reaches the
// page, and a killed or timed-out program has no exit code at all.
test('events sent before the spawn reply are kept, and a killed program is an error', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const listeners = {};
    let n = 0;
    window.listenThisWindow = async (event, cb) => {
      (listeners[event] = listeners[event] || []).push(cb);
      return () => {};
    };
    let script = [];
    window.__TAURI__ = {
      core: {
        invoke: async (cmd) => {
          if (cmd !== 'plugin_exec_spawn') return;
          const procId = 'px-early-' + (++n);
          for (const ev of script) {
            for (const cb of listeners['plugin://exec-event'] || []) cb({ payload: { procId, ...ev } });
          }
          return { procId, pid: 1 };
        },
      },
    };
    const cp = _evalPlugin('module.exports = require("child_process");', 'cp-early', '', null);
    const run = () => Promise.race([
      new Promise(res => cp.execFile('/usr/bin/git', ['x'], (err, out) => res({
        err: err && { code: err.code, signal: err.signal, killed: err.killed }, out,
      }))),
      new Promise(res => setTimeout(() => res('hung'), 500)),
    ]);
    const res = {};
    script = [{ kind: 'stdout', dataBase64: btoa('early') }, { kind: 'exit', code: 0 }];
    res.early = await run();
    script = [{ kind: 'stdout', dataBase64: btoa('part') }, { kind: 'exit', signal: 'SIGTERM', timedOut: true }];
    res.timedOut = await run();
    return res;
  });
  expect(r.early).toEqual({ err: null, out: 'early' });
  expect(r.timedOut).toEqual({ err: { code: null, signal: 'SIGTERM', killed: true }, out: 'part' });
});
