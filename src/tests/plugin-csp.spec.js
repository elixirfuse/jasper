// Plugins load without 'unsafe-eval': the real index.html under the app's CSP
// with that one source taken out. Rust's part (tickets, the pin) is covered by
// commands/plugin_script_tests.rs.
//
// page.evaluate itself is exempt from the page's CSP, so whether eval is
// refused is asked from inside the plugin's own code, never from the test.
const fs = require('fs');
const path = require('path');
const { test, expect } = require('@playwright/test');

const CONF = path.join(__dirname, '..', '..', 'src-tauri', 'tauri.conf.json');
const appCsp = JSON.parse(fs.readFileSync(CONF, 'utf8')).app.security.csp;
const strictCsp = appCsp.replace(" 'unsafe-eval'", '');

// The Windows form of the scheme. Playwright cannot answer `jasper-plugin:`.
const HOST = 'http://jasper-plugin.localhost';
const PARAMS = fs.readFileSync(path.join(__dirname, '..', 'js', 'plugins', 'plugin_loader.js'), 'utf8')
  .match(/_PLUGIN_WRAPPER_PARAMS = '([^']+)'/)[1];
const EVAL_PROBE = "(() => { try { return (0, eval)('1'); } catch (e) { return e.name; } })()";

// Loads one plugin through the real loader and reports what became of it.
async function load(page, { code, manifest = { id: 'p', name: 'P', version: '1.0.0' }, csp = strictCsp }) {
  await page.route('**/index.html', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), 'content-security-policy': csp } });
  });
  await page.route(HOST + '/**', route => route.fulfill(route.request().url().endsWith('/ticket')
    ? {
      status: 200,
      headers: { 'content-type': 'text/javascript; charset=utf-8', 'access-control-allow-origin': new URL(page.url()).origin },
      body: `document.currentScript.__jasperFactory=(function(Blob){return function(${PARAMS}){\n${code}\nreturn module.exports;};});`,
    }
    : { status: 403, body: '' }));
  await page.goto('/index.html');
  return page.evaluate(async ({ code, manifest, host }) => {
    const worker = manifest.jasper?.runtime === 'worker';
    window.__TAURI__ = { core: { invoke: async (cmd) => {
      if (cmd !== 'prepare_trusted_plugin') return null;
      return worker ? { manifest, code } : { manifest, url: host + (window.__ticket || '/ticket') };
    } } };
    window.showToast = (m) => { window.__toast = m; };
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/v');
    await window._loadPlugins([{ id: 'p', dir: '.jasper/plugins/p' }], app);
    return {
      loaded: _loadedPlugins.has('p'),
      error: window._pluginLoadError('p')?.message ?? null,
      seen: window.__seen ?? null,
      toast: window.__toast ?? null,
      scripts: document.querySelectorAll('script[src*="jasper-plugin"]').length,
    };
  }, { code, manifest, host: HOST });
}

const PLUGIN = `const { Plugin } = require('obsidian');
module.exports = class extends Plugin { onload() { window.__seen = [this.manifest.id, ${EVAL_PROBE}]; } };`;

test('the CSP under test is the app\'s, without unsafe-eval', () => {
  expect(appCsp).toContain("script-src 'self' ");
  expect(strictCsp).not.toContain('unsafe-eval');
});

test('a plugin loads and runs on a page that refuses eval', async ({ page }) => {
  expect(await load(page, { code: PLUGIN })).toMatchObject({
    loaded: true, error: null, seen: ['p', 'EvalError'], scripts: 0,
  });
});

test('a syntax error is reported for its plugin', async ({ page }) => {
  const r = await load(page, { code: 'let = ;' });
  expect(r).toMatchObject({ loaded: false, scripts: 0 });
  expect(r.error).toMatch(/^SyntaxError: Unexpected token/);
});

test('code that throws while loading leaves none of the temporary globals', async ({ page }) => {
  const r = await load(page, { code: 'throw new TypeError("boom")' });
  expect(r).toMatchObject({ loaded: false, error: 'TypeError: boom' });
  expect(await page.evaluate(() => ['require', 'process', 'Buffer'].filter(k => k in window))).toEqual([]);
});

test('a script Rust refuses is a load error', async ({ page }) => {
  await page.addInitScript(() => { window.__ticket = '/spent'; });
  expect(await load(page, { code: PLUGIN })).toMatchObject({
    loaded: false, seen: null, error: 'Error: the plugin code was refused', scripts: 0,
  });
});

test('a worker plugin runs on a page that refuses eval', async ({ page }) => {
  // Outside the class, whose body is always strict.
  const code = `const sloppy = (function () { return this === self; })();
    module.exports = class { constructor(api) { this.api = api; }
      onload() { return this.api.ui.notice(${EVAL_PROBE} + ' sloppy=' + sloppy); } };`;
  const manifest = { id: 'p', name: 'P', version: '1.0.0', jasper: { runtime: 'worker' } };
  // The bootstrap's strict mode must not reach the plugin.
  expect(await load(page, { code, manifest })).toMatchObject({ loaded: true, error: null, toast: 'EvalError sloppy=true' });
  const broken = await load(page, { code: 'let = ;', manifest });
  expect(broken).toMatchObject({ loaded: false });
  expect(broken.error).toContain('SyntaxError');
});

test('the CSP takes plugin code from its own scheme and from nowhere else', async ({ page }) => {
  await load(page, { code: PLUGIN });
  const blocked = await page.evaluate(async () => {
    const seen = [];
    document.addEventListener('securitypolicyviolation', e => seen.push(e.blockedURI.split(':')[0]));
    for (const src of [
      'http://jasper-vault.localhost/token/evil.js',
      'https://evil.example/x.js',
      URL.createObjectURL(new Blob(['window.__evil = 1'])),
      'data:text/javascript,window.__evil=1',
    ]) {
      await new Promise(r => {
        const s = document.createElement('script');
        s.src = src;
        s.onload = s.onerror = r;
        document.head.append(s);
      });
    }
    await new Promise(r => setTimeout(r, 100));
    return { seen, ran: 'evil' in window || '__evil' in window };
  });
  expect(blocked).toEqual({ seen: ['http', 'https', 'blob', 'data'], ran: false });
});
