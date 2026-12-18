// Load-only Node stand-ins (node_standins.js), checked against the real
// index.html script order. User decision 2026-12-18: Copilot loads
// child_process, net, readline and async_hooks at startup for its
// local-agent backends, so it gets modules that load and refuse every
// capability call. `process` and `string_decoder` are harmless for all.
const { test, expect } = require('@playwright/test');

async function run(page, id, body) {
  return page.evaluate(([pid, src]) => {
    try {
      const out = _evalPlugin(src, pid, '', null);
      return { ok: true, value: out };
    } catch (e) {
      return { ok: false, error: String(e && e.message || e), module: e && e.module };
    }
  }, [id, body]);
}

test.beforeEach(async ({ page }) => {
  await page.goto('/index.html');
});

test('copilot gets load-only child_process, net, readline and async_hooks', async ({ page }) => {
  const r = await run(page, 'copilot', `
    const cp = require('node:child_process'), net = require('net'),
      rl = require('readline'), ah = require('node:async_hooks');
    const tryIt = f => { try { f(); return 'ran'; } catch (e) { return e.code; } };
    const als = new ah.AsyncLocalStorage();
    module.exports = {
      spawn: tryIt(() => cp.spawn('ls')),
      execFile: tryIt(() => cp.execFile('ls')),
      connect: tryIt(() => net.createConnection(80)),
      socket: tryIt(() => new net.Socket()),
      rl: tryIt(() => rl.createInterface({})),
      ipv4: net.isIPv4('10.0.0.1'), notIpv4: net.isIPv4('10.0.0.256'),
      ipv6: net.isIPv6('::1'), notIpv6: net.isIPv6('example.com'),
      isIP: [net.isIP('1.2.3.4'), net.isIP('fe80::1'), net.isIP('x')],
      inside: als.run(7, () => als.getStore()), outside: als.getStore(),
      frozen: Object.isFrozen(cp) && Object.isFrozen(net),
    };`);
  expect(r.ok).toBe(true);
  expect(r.value).toEqual({
    spawn: 'ERR_NOT_SUPPORTED', execFile: 'ERR_NOT_SUPPORTED',
    connect: 'ERR_NOT_SUPPORTED', socket: 'ERR_NOT_SUPPORTED', rl: 'ERR_NOT_SUPPORTED',
    ipv4: true, notIpv4: false, ipv6: true, notIpv6: false, isIP: [4, 6, 0],
    inside: 7, outside: undefined, frozen: true,
  });
});

test('templater still gets only child_process', async ({ page }) => {
  const ok = await run(page, 'templater-obsidian', `module.exports = typeof require('child_process').exec;`);
  expect(ok).toEqual({ ok: true, value: 'function' });
  const net = await run(page, 'templater-obsidian', `require('net')`);
  expect(net.ok).toBe(false);
  expect(net.error).toMatch(/not supported/);
});

test('other plugins keep the clear refusal for refusing stand-ins', async ({ page }) => {
  for (const mod of ['child_process', 'net', 'readline', 'async_hooks']) {
    const r = await run(page, 'some-plugin', `require('${mod}')`);
    expect(r.ok, mod).toBe(false);
    expect(r.error, mod).toMatch(/not supported/);
  }
});

test('every plugin gets process and a UTF-8 StringDecoder', async ({ page }) => {
  const r = await run(page, 'some-plugin', `
    const p = require('node:process'), { StringDecoder } = require('string_decoder');
    const d = new StringDecoder('utf8');
    const bytes = new TextEncoder().encode('é✓');
    // Split inside a multi-byte sequence: the decoder must hold it back.
    const a = d.write(bytes.slice(0, 1)), b = d.write(bytes.slice(1, 4)), c = d.end(bytes.slice(4));
    let latin1;
    try { new StringDecoder('latin1'); latin1 = 'ran'; } catch (e) { latin1 = e.code; }
    module.exports = { same: p === process, cwd: p.cwd(), env: p.env.NODE_ENV,
      text: a + b + c, a, latin1 };`);
  expect(r.ok).toBe(true);
  expect(r.value).toEqual({ same: true, cwd: '/', env: 'production', text: 'é✓', a: '', latin1: 'ERR_NOT_SUPPORTED' });
});

// Copilot's bundle opens with `var process = globalThis.process || {stub}`,
// replacing the process parameter, so the frozen process is on globalThis
// for the synchronous eval only (same rule as window.require).
test('globalThis.process is the frozen process during eval only', async ({ page }) => {
  const r = await page.evaluate(() => {
    const before = 'process' in window;
    const out = _evalPlugin(`var process = globalThis.process || { stub: true };
      module.exports = { stdoutTTY: process.stdout && process.stdout.isTTY, stub: !!process.stub };`, 'p1', '', null);
    let threw = false;
    try { _evalPlugin('throw new Error("boom")', 'p2', '', null); } catch (_) { threw = true; }
    return { before, out, threw, after: 'process' in window };
  });
  expect(r).toEqual({ before: false, out: { stdoutTTY: false, stub: false }, threw: true, after: false });
});

test('fs.constants, neutral os values, and SharedArrayBuffer for copilot only', async ({ page }) => {
  // The vault fs shim needs an app; no IPC is made for these reads.
  await page.evaluate(() => { window.__pluginApp = new window.__obsidianModule.App(); });
  const r = await run(page, 'copilot', `
    const fs = require('fs'), os = require('os');
    module.exports = { rd: fs.constants.O_RDONLY, nb: typeof require('fs/promises').constants.O_NONBLOCK,
      home: os.homedir(), tmp: os.tmpdir(), user: typeof os.userInfo,
      sab: new Int32Array(new SharedArrayBuffer(4)).length };`);
  expect(r).toEqual({ ok: true, value: { rd: 0, nb: 'number', home: '/', tmp: '/tmp', user: 'undefined', sab: 1 } });
  const other = await run(page, 'some-plugin', `module.exports = typeof SharedArrayBuffer;`);
  const pageHas = await page.evaluate(() => typeof SharedArrayBuffer);
  expect(other).toEqual({ ok: true, value: pageHas });
});

// Copilot reads window.require after load for its Obsidian CLI check
// (`window.require("electron").ipcRenderer.sendSync("cli")`). User decision
// 2026-12-18: a lasting window.require for copilot only, visible only to
// code whose stack runs through copilot's main.js, handing out inert
// stand-ins.
test('a lasting window.require reaches only copilot code, with an inert electron', async ({ page }) => {
  const r = await page.evaluate(() => {
    const probe = `module.exports = () => {
      if (typeof window.require !== 'function') return 'none';
      const e = window.require('electron');
      let cp; try { window.require('child_process').execFile('x'); cp = 'ran'; } catch (err) { cp = err.code; }
      return { cli: e.ipcRenderer.sendSync('cli', null), cp };
    };`;
    const copilot = _evalPlugin(probe, 'copilot', '', null);
    const other = _evalPlugin(probe, 'other-plugin', '', null);
    const out = { fromCopilot: copilot(), fromOther: other(), fromPage: typeof window.require };
    window.__jasperUnregisterLastingRequire('copilot');
    out.afterUnload = copilot();
    out.pageAfter = 'require' in window;
    return out;
  });
  expect(r).toEqual({
    fromCopilot: { cli: undefined, cp: 'ERR_NOT_SUPPORTED' },
    fromOther: 'none', fromPage: 'undefined', afterUnload: 'none', pageAfter: false,
  });
});
