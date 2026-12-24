// Tests for client-only `http`/`https`, capability-gated `child_process`,
// and narrow safe `electron` shims.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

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
      args: a.req.args,
    }));

    return { syncCodes, ef, ex, spawns };
  });
  for (const [k, v] of Object.entries(r.syncCodes)) expect(v, k).toBe('ERR_NOT_SUPPORTED');
  expect(r.ef).toEqual({ stdout: 'out:git', stderr: 'err' });
  expect(r.ex.stderr).toBe('err');
  expect(r.spawns[0]).toEqual({ pluginId: 'git-probe', program: 'git', shell: false, args: ['status'] });
  expect(r.spawns[1].shell).toBe(true);
  expect(r.spawns[1].args.slice(1)).toEqual(['echo hi']); // after -c, or /C on Windows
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

// Runs `fn` in the page with a scripted backend: `script(emit, args)` answers
// one plugin_request_url_stream call; `calls` records every invoke.
async function withHttp(page, fn) {
  return page.evaluate(async (src) => {
    const listeners = {};
    const env = { calls: [], script: null };
    window.listenThisWindow = async (event, cb) => { listeners[event] = cb; return () => {}; };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      env.calls.push([cmd, args]);
      if (cmd !== 'plugin_request_url_stream') return true;
      const emit = (payload) => listeners['plugin://http-stream']({ payload: { streamId: args.streamId, ...payload } });
      return env.script(emit, args);
    } } };
    env.https = _evalPlugin('module.exports = require("https");', 'http-life', '', null);
    env.aborts = () => env.calls.filter(([c]) => c === 'plugin_abort_http_stream').map(([, a]) => a.streamId);
    env.sent = () => env.calls.filter(([c]) => c === 'plugin_request_url_stream').map(([, a]) => a);
    env.wait = (ms) => new Promise((r) => setTimeout(r, ms));
    env.within = (p) => Promise.race([p, env.wait(800).then(() => 'hung')]);
    return (0, eval)(`(${src})`)(env);
  }, fn.toString());
}

test('an http timeout is idle time, and a request destroyed after it settles', async ({ page }) => {
  const r = await withHttp(page, async (env) => {
    const out = {};
    const events = (req, log) => {
      for (const ev of ['timeout', 'error', 'close']) req.on(ev, (e) => log.push(e?.code ? `${ev}:${e.code}` : ev));
    };
    // Chunks for longer than the timeout, none of the gaps as long as it.
    env.script = async (emit) => {
      emit({ kind: 'headers', status: 200, headers: {} });
      for (let i = 0; i < 8; i++) { await env.wait(50); emit({ kind: 'chunk', dataBase64: btoa(String(i)) }); }
      emit({ kind: 'end' });
    };
    const log = [];
    let body = '';
    const req = env.https.get('https://a.example/', { timeout: 250 }, (res) => {
      log.push('response');
      res.on('data', (c) => { body += c.toString(); });
      res.on('end', () => log.push('end'));
    });
    events(req, log);
    await env.within(new Promise((res) => req.on('close', res)));
    await env.wait(300);
    out.active = [body, log.join()];

    // No answer at all.
    env.script = () => new Promise(() => {});
    const silent = [];
    const req2 = env.https.get('https://a.example/', { timeout: 30 });
    events(req2, silent);
    req2.on('timeout', () => req2.destroy());
    await env.within(new Promise((res) => req2.on('close', res)));
    out.silent = silent.join();

    // An answer that stops half-way: whoever reads the body hears of it.
    env.script = (emit) => { emit({ kind: 'headers', status: 200, headers: {} }); return new Promise(() => {}); };
    out.halfway = await env.within(new Promise((resolve) => {
      const req3 = env.https.get('https://a.example/', { timeout: 30 }, async (res) => {
        try { for await (const _ of res) { /* none */ } resolve('ended'); } catch (e) { resolve(e.code); }
      });
      req3.on('timeout', () => req3.destroy());
    }));

    // An empty body read late, after its end has arrived.
    env.script = async (emit) => { emit({ kind: 'headers', status: 204, headers: {} }); emit({ kind: 'end' }); };
    out.empty = await env.within(new Promise((resolve) => {
      env.https.get('https://a.example/', async (res) => {
        await env.wait(20);
        let n = 0;
        for await (const _ of res) n++;
        resolve(n);
      });
    }));
    // The command can fail before its 'error' event arrives.
    env.script = async (emit) => { emit({ kind: 'headers', status: 200, headers: {} }); throw { code: 'Io', message: 'cut' }; };
    out.cut = await env.within(new Promise((resolve) => {
      env.https.get('https://a.example/', (res) => { res.on('error', (e) => resolve(e.message)); res.resume(); });
    }));
    return out;
  });
  expect(r).toEqual({
    active: ['01234567', 'response,end,close'],
    silent: 'timeout,error:ECONNRESET,close',
    halfway: 'ECONNRESET',
    empty: 0,
    cut: 'cut',
  });
});

test('res.destroy() and unloading the plugin abort the stream on the backend', async ({ page }) => {
  const r = await withHttp(page, async (env) => {
    const out = {};
    let emitLast = null;
    env.script = (emit) => { emitLast = emit; emit({ kind: 'headers', status: 200, headers: {} }); return new Promise(() => {}); };
    await env.within(new Promise((res) => env.https.get('https://a.example/big', (m) => { m.destroy(); m.destroy(); m.on('close', res); })));
    out.destroyed = env.aborts().join() === env.sent()[0].streamId;

    const got = [];
    await new Promise((res) => env.https.get('https://a.example/events', (m) => {
      m.on('data', (c) => got.push(c.toString()));
      m.on('error', (e) => got.push(e.message));
      res();
    }));
    emitLast({ kind: 'chunk', dataBase64: btoa('one') });
    await env.wait(5);
    // Another plugin's stream is left alone.
    const other = _evalPlugin('module.exports = require("https");', 'http-other', '', null);
    await new Promise((res) => other.get('https://b.example/', res));
    _loadedPlugins.set('http-life', { unload() {} });
    await _unloadOnePlugin('http-life');
    emitLast({ kind: 'chunk', dataBase64: btoa('two') });
    await env.wait(5);
    const [, second, third] = env.sent().map((a) => a.streamId);
    out.unloaded = [env.aborts().slice(1).join() === second, env.aborts().includes(third)];
    out.got = got;
    return out;
  });
  expect(r).toEqual({ destroyed: true, unloaded: [true, false], got: ['one'] });
});

test('http credentials become a Basic header, and url.parse() keeps the path', async ({ page }) => {
  const r = await withHttp(page, async (env) => {
    env.script = async (emit) => { emit({ kind: 'headers', status: 200, headers: {} }); emit({ kind: 'end' }); };
    const url = _evalPlugin('module.exports = require("url");', 'http-life', '', null);
    const send = (...args) => env.within(new Promise((res) => env.https.get(...args).on('close', res)));
    await send('https://us%40er:p%C3%A9@a.example/feed');
    await send({ hostname: 'a.example', auth: 'u:p' });
    await send({ hostname: 'a.example', auth: 'u:p', headers: { authorization: 'Bearer t' } });
    await send(url.parse('https://u:p@a.example/b/c?d=1'));
    await send('https://a.example/');
    return env.sent().map((a) => [a.req.url, a.req.headers]);
  });
  const b64 = (t) => 'Basic ' + Buffer.from(t, 'utf8').toString('base64');
  expect(r).toEqual([
    ['https://a.example/feed', { Authorization: b64('us@er:p\u00e9') }],
    ['https://a.example/', { Authorization: b64('u:p') }],
    ['https://a.example/', { authorization: 'Bearer t' }],
    ['https://a.example/b/c?d=1', { Authorization: b64('u:p') }],
    ['https://a.example/', null],
  ]);
});

test('shell: true hands the whole line to the shell, and promisified exec gives { stdout, stderr }', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const listeners = {};
    const reqs = [];
    window.listenThisWindow = async (event, cb) => { listeners[event] = cb; return () => {}; };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      if (cmd !== 'plugin_exec_spawn') return;
      reqs.push(args.req);
      const procId = 'px-sh-' + reqs.length;
      const emit = (payload) => listeners['plugin://exec-event']({ payload: { procId, ...payload } });
      setTimeout(() => {
        emit({ kind: 'stdout', dataBase64: btoa('out') });
        emit({ kind: 'stderr', dataBase64: btoa('err') });
        emit({ kind: 'exit', code: args.req.args.includes('bad') ? 3 : 0 });
      }, 5);
      return { procId, pid: 1 };
    } } };
    const cp = _evalPlugin('module.exports = require("child_process");', 'cp-shell', '', null);
    const util = _evalPlugin('module.exports = require("util");', 'cp-shell', '', null);
    const done = (child) => new Promise((res) => child.on('close', res));
    await done(cp.spawn('git status', { shell: true }));
    await done(cp.spawn('git', ['log', '-1'], { shell: true }));
    await done(cp.spawn('git', ['log', '-1']));
    const viaExec = await util.promisify(cp.exec)('git status');
    const viaFile = await util.promisify(cp.execFile)('git', ['status'], { timeout: 1000 });
    const failed = await util.promisify(cp.execFile)('git', ['bad']).catch((e) => ({ code: e.code, stdout: e.stdout, stderr: e.stderr }));
    return { reqs: reqs.map((q) => [q.shell, q.args]), viaExec, viaFile, failed };
  });
  const flag = r.reqs[0][1][0];
  expect(['-c', '/C']).toContain(flag);
  expect(r.reqs.slice(0, 4)).toEqual([
    [true, [flag, 'git status']],
    [true, [flag, 'git log -1']],
    [false, ['log', '-1']],
    [true, [flag, 'git status']],
  ]);
  expect(r.viaExec).toEqual({ stdout: 'out', stderr: 'err' });
  expect(r.viaFile).toEqual({ stdout: 'out', stderr: 'err' });
  expect(r.failed).toEqual({ code: 3, stdout: 'out', stderr: 'err' });
});

test('a plugin unloaded before its first request is sent sends nothing', async ({ page }) => {
  const sent = await withHttp(page, async (env) => {
    env.script = () => null;
    let ready;
    const listening = new Promise((res) => { ready = res; });
    window.listenThisWindow = async () => { await listening; return () => {}; };
    env.https.get('https://a.example/');
    await env.wait(5);
    _loadedPlugins.set('http-life', { unload() {} });
    await _unloadOnePlugin('http-life');
    ready();
    await env.wait(5);
    return env.sent().length;
  });
  expect(sent).toBe(0);
});

test('a failed stdin write still closes the input of the program', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const stdin = [];
    window.listenThisWindow = async () => () => {};
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      if (cmd === 'plugin_exec_spawn') return { procId: 'px-in', pid: 1 };
      if (cmd !== 'plugin_exec_write_stdin') return null;
      stdin.push([!!args.dataBase64, args.close]);
      if (args.dataBase64) throw 'stdin chunk exceeds max';
    } } };
    const cp = _evalPlugin('module.exports = require("child_process");', 'cp-stdin', '', null);
    const child = cp.spawn('cat', []);
    child.stdin.write('too much');
    child.stdin.end();
    await new Promise((res) => setTimeout(res, 20));
    return stdin;
  });
  expect(r).toEqual([[true, false], [false, true]]);
});
