// Load-only Node stand-ins (node_standins.js), checked against the real
// index.html script order. User decision 2026-12-18: Copilot loads
// child_process, net, readline and async_hooks at startup for its
// local-agent backends, so it gets modules that load and refuse every
// capability call. `process` and `string_decoder` are harmless for all.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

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

test('copilot gets load-only net, readline, async_hooks and capability-gated child_process', async ({ page }) => {
  const r = await run(page, 'copilot', `
    const cp = require('node:child_process'), net = require('net'),
      rl = require('readline'), ah = require('node:async_hooks');
    const tryIt = f => { try { f(); return 'ran'; } catch (e) { return e.code; } };
    const als = new ah.AsyncLocalStorage();
    module.exports = {
      spawnSync: tryIt(() => cp.spawnSync('ls')),
      execSync: tryIt(() => cp.execSync('ls')),
      fork: tryIt(() => cp.fork('x.js')),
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
    spawnSync: 'ERR_NOT_SUPPORTED', execSync: 'ERR_NOT_SUPPORTED', fork: 'ERR_NOT_SUPPORTED',
    connect: 'ERR_NOT_SUPPORTED', socket: 'ERR_NOT_SUPPORTED', rl: 'ERR_NOT_SUPPORTED',
    ipv4: true, notIpv4: false, ipv6: true, notIpv6: false, isIP: [4, 6, 0],
    inside: 7, outside: undefined, frozen: true,
  });
});

test('templater gets capability-gated child_process and still refuses net', async ({ page }) => {
  const ok = await run(page, 'templater-obsidian', `module.exports = typeof require('child_process').exec;`);
  expect(ok).toEqual({ ok: true, value: 'function' });
  const net = await run(page, 'templater-obsidian', `require('net')`);
  expect(net.ok).toBe(false);
  expect(net.error).toMatch(/not supported/);
});

test('other plugins keep the clear refusal for refusing stand-ins and raw modules', async ({ page }) => {
  for (const mod of ['net', 'readline', 'async_hooks', 'vm', 'tls']) {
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
// 2026-12-18: a lasting window.require for copilot only. It sits on a window
// handed to copilot's own scope, so it cannot depend on Error.stack (WebKit
// leaves evaluated code's sourceURL out of it: the live app failed on that).
test('only copilot gets a window with require, and the page window is untouched', async ({ page }) => {
  const r = await page.evaluate(() => {
    const probe = `module.exports = () => {
      if (typeof window.require !== 'function') return 'none';
      const e = window.require('electron');
      let cp; try { window.require('child_process').execSync('x'); cp = 'ran'; } catch (err) { cp = err.code; }
      return { cli: e.ipcRenderer.sendSync('cli', null), cp };
    };`;
    const copilot = _evalPlugin(probe, 'copilot', '', null);
    const other = _evalPlugin(probe, 'other-plugin', '', null);
    return { fromCopilot: copilot(), fromOther: other(), fromPage: typeof window.require, inPage: 'require' in window };
  });
  expect(r).toEqual({
    fromCopilot: { cli: undefined, cp: 'ERR_NOT_SUPPORTED' },
    fromOther: 'none', fromPage: 'undefined', inPage: false,
  });
});

test("copilot's window behaves like the real one", async ({ page }) => {
  const r = await page.evaluate(async () => {
    const run = _evalPlugin(`module.exports = async () => {
      let heard = 0;
      const on = () => heard++;
      window.addEventListener('probe', on);
      window.dispatchEvent(new window.CustomEvent('probe'));
      window.removeEventListener('probe', on);
      window.dispatchEvent(new window.CustomEvent('probe'));
      await new Promise(r => window.setTimeout(r, 1));
      window.__copilotProbe = 7;
      return {
        heard, self: window.window === window, doc: window.document === document,
        node: document.body instanceof window.Node, style: window.getComputedStyle(document.body).display,
        media: typeof window.matchMedia('(min-width: 1px)').matches, width: window.innerWidth > 0,
        stable: window.getComputedStyle === window.getComputedStyle,
      };
    };`, 'copilot', '', null);
    const out = await run();
    out.written = window.__copilotProbe;
    return out;
  });
  expect(r).toEqual({ heard: 1, self: true, doc: true, node: true, style: expect.any(String),
    media: 'boolean', width: true, stable: true, written: 7 });
});

test('Notice has Obsidian\'s shape and plugins can read protocol handlers', async ({ page }) => {
  const r = await page.evaluate(async () => {
    const { Notice, App, Plugin } = window.__obsidianModule;
    const n = new Notice('hello', 0);
    let clicked = 0;
    n.setAutoHide(0).addButton('Undo', () => clicked++);
    const shape = {
      inner: n.containerEl.contains(n.messageEl) && n.containerEl !== n.messageEl, text: n.messageEl.textContent,
      cls: n.containerEl.className,
    };
    n.setMessage('changed');
    shape.buttonKept = !!n.containerEl.querySelector('.notice-cta');
    n.containerEl.querySelector('.notice-cta').click();
    const app = new App();
    const p = new Plugin(app, { id: 'p' });
    await p.load();
    const before = app.workspace.protocolHandlers.has('cb');
    p.registerObsidianProtocolHandler('cb', () => {});
    const during = app.workspace.protocolHandlers.has('cb');
    p.unload();
    return { shape, clicked, gone: !n.containerEl.isConnected, before, during, after: app.workspace.protocolHandlers.has('cb') };
  });
  expect(r).toEqual({
    shape: { inner: true, text: 'hello', cls: 'notice', buttonKept: true },
    clicked: 1, gone: true, before: false, during: true, after: false,
  });
});

// Dataview reads `leaf.view.editor.cm` on every Markdown leaf at each
// layout-change; a null editor in reading view threw there (live run).
test('MarkdownView.editor in reading view reads the note and refuses writes', async ({ page }) => {
  const r = await page.evaluate(() => {
    const { App, MarkdownView } = window.__obsidianModule;
    const app = window.__pluginApp = new App();
    const tab = { id: 't', type: 'md', path: 'N.md', content: 'one\ntwo', readingView: true };
    state.workspace = { activeLeafId: 'l', root: { kind: 'leaf', id: 'l', tabs: [tab], activeTabId: 't' } };
    const ed = new MarkdownView({ app, _jasperLeafId: 'l' }).editor;
    ed.setValue('gone'); ed.replaceSelection?.('x');
    return { cm: ed.cm, value: ed.getValue(), line: ed.getLine(1), lines: ed.lineCount(), tab: tab.content,
      active: app.workspace.activeEditor };
  });
  expect(r).toEqual({ cm: null, value: 'one\ntwo', line: 'two', lines: 2, tab: 'one\ntwo', active: null });
});

// Dataview's refresh and nine top-25 plugins' saves use debounce(fn, ms, true).
// The flag used to mean "run now, drop the rest", which lost the last save.
test('debounce always delivers the last call, as in Obsidian', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const { debounce } = window.__obsidianModule;
    const wait = ms => new Promise(res => setTimeout(res, ms));
    const reset = []; const fixed = []; const manual = [];
    const d1 = debounce(v => reset.push(v), 80, true);
    d1(1); d1(2); const self = d1(3) === d1;
    const early = reset.length;
    const t0 = performance.now();
    let at = null;
    const d2 = debounce(v => { fixed.push(v); at = performance.now() - t0; }, 80);
    d2('a');
    const tick = setInterval(() => d2('b'), 10);
    await wait(130);
    clearInterval(tick);
    d2.cancel();
    const d3 = debounce(v => { manual.push(v); return v; }, 5000, true);
    const idle = d3.run();
    d3('x');
    const ran = d3.run();
    d3('y').cancel();
    return { early, self, reset, fixedFirst: fixed[0], fixedInTime: at !== null, idle: idle === undefined, ran, manual, afterCancel: d3.run() === undefined };
  });
  expect(r).toEqual({
    early: 0, self: true, reset: [3], fixedFirst: 'b', fixedInTime: true,
    idle: true, ran: 'x', manual: ['x'], afterCancel: true,
  });
});

// Git reads `global.Buffer` once, at the top of its bundle, never the bare name.
test('global.Buffer is there during eval only', async ({ page }) => {
  const r = await page.evaluate(() => {
    const out = _evalPlugin(`const B = global.Buffer;
      module.exports = { same: B === Buffer, joined: B.concat([B.from('a'), B.from('b')]).toString() };`, 'p1', '', null);
    let threw = false;
    try { _evalPlugin('throw new Error("boom")', 'p2', '', null); } catch (_) { threw = true; }
    return { out, threw, after: 'Buffer' in window };
  });
  expect(r).toEqual({ out: { same: true, joined: 'ab' }, threw: true, after: false });
});

// With SSH_ASKPASS unset, Git starts a local server for its password prompt,
// which Jasper refuses, and then never becomes ready. Empty means "no prompt".
test('only the Git plugin sees an empty SSH_ASKPASS', async ({ page }) => {
  const r = await page.evaluate(() => {
    const code = `module.exports = { env: { ...process.env }, frozen: Object.isFrozen(process) && Object.isFrozen(process.env), kept: process.platform === require('process').platform };`;
    return { git: _evalPlugin(code, 'obsidian-git', '', null), other: _evalPlugin(code, 'other', '', null) };
  });
  expect(r).toEqual({
    git: { env: { NODE_ENV: 'production', SSH_ASKPASS: '' }, frozen: true, kept: true },
    other: { env: { NODE_ENV: 'production' }, frozen: true, kept: true },
  });
});

test('Git gets its shell import switched off, other plugins their settings as saved', async ({ page }) => {
  await page.goto('/index.html');
  const seen = await page.evaluate(async () => {
    const { Plugin } = window.__obsidianModule;
    const load = async (id, saved) => {
      window.__TAURI__ = { core: { invoke: async cmd => (cmd === 'read_plugin_data' ? saved : null) } };
      return new Plugin({}, { id, dir: '.jasper/plugins/' + id }).loadData();
    };
    return [
      await load('obsidian-git', null),
      await load('obsidian-git', { importShellEnvironment: true, commitMessage: 'x' }),
      await load('other', { importShellEnvironment: true }),
      await load('other', null),
    ];
  });
  expect(seen).toEqual([
    { importShellEnvironment: false },
    { importShellEnvironment: false, commitMessage: 'x' },
    { importShellEnvironment: true },
    null,
  ]);
});
