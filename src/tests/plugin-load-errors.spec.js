// Plugin loader failures and the Node `events` surface, checked against the
// real index.html (its script order, I18n and Settings row renderer).
// 2026-12-18 corpus run: Claudian died at eval on `events.setMaxListeners`,
// and the seven plugins that failed to load only logged to the console.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

test('require("events") carries Node\'s module-level functions', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    // Claudian 2.3.61's patch, verbatim apart from names: it runs at eval.
    const mod = _evalPlugin(`
      function isSignal(n){return !!n&&typeof n=="object"&&typeof n.aborted=="boolean"&&typeof n.addEventListener=="function"}
      function patch(){let n=require("events");if(n.setMaxListeners.__electronPatched)return;let e=n.setMaxListeners,t=function(...r){try{return Reflect.apply(e,this,r)}catch(s){let o=r[0],a=r.slice(1);if((o===void 0||typeof o=="number"&&o>=0)&&a.length>0&&a.every(isSignal))return;throw s}};t.__electronPatched=!0,n.setMaxListeners=t}
      patch();
      module.exports = { events: require("events"), nodeEvents: require("node:events") };
    `, 'events-probe', '', window.__pluginApp || null);
    const E = mod.events;
    const out = {
      patched: E.setMaxListeners.__electronPatched === true,
      sameModule: mod.nodeEvents === E && E.EventEmitter === E,
      rejectionSymbol: E.captureRejectionSymbol === Symbol.for('nodejs.rejection'),
      errorMonitor: typeof E.errorMonitor,
    };
    const ee = new E();
    out.defaultMax = [E.defaultMaxListeners, ee.getMaxListeners(), E.getMaxListeners(ee)];
    E.setMaxListeners(20, ee, new AbortController().signal);
    out.afterTargets = [ee.getMaxListeners(), E.defaultMaxListeners];
    E.setMaxListeners(15);
    out.afterDefault = [E.defaultMaxListeners, new E().getMaxListeners()];
    E.defaultMaxListeners = 10;
    try { E.setMaxListeners(-1); out.negative = 'no throw'; } catch (e) { out.negative = e.name; }

    const fn = () => {};
    ee.on('x', fn);
    out.listeners = E.getEventListeners(ee, 'x').length === 1 && E.listenerCount(ee, 'x') === 1;
    out.domListeners = E.getEventListeners(new EventTarget(), 'x').length;

    const once = E.once(ee, 'ready');
    ee.emit('ready', 1, 2);
    out.once = await once;
    const failed = E.once(ee, 'never');
    ee.emit('error', new Error('bad'));
    out.onceError = await failed.then(() => 'resolved', e => e.message);
    const ac = new AbortController();
    const aborted = E.once(ee, 'never', { signal: ac.signal });
    ac.abort();
    out.onceAbort = await aborted.then(() => 'resolved', e => e.name);
    const target = new EventTarget();
    const domOnce = E.once(target, 'ping');
    target.dispatchEvent(new Event('ping'));
    out.domOnce = (await domOnce)[0].type;

    const it = E.on(ee, 'tick');
    ee.emit('tick', 'a');
    ee.emit('tick', 'b');
    out.iter = [(await it.next()).value[0], (await it.next()).value[0]];
    await it.return();
    out.iterDone = (await it.next()).done && ee.listenerCount('tick') === 0;
    return out;
  });
  expect(r).toEqual({
    patched: true,
    sameModule: true,
    rejectionSymbol: true,
    errorMonitor: 'symbol',
    defaultMax: [10, 10, 10],
    afterTargets: [20, 10],
    afterDefault: [15, 15],
    negative: 'RangeError',
    listeners: true,
    domListeners: 0,
    once: [1, 2],
    onceError: 'bad',
    onceAbort: 'AbortError',
    domOnce: 'ping',
    iter: ['a', 'b'],
    iterDone: true,
  });
});

test('a plugin that fails to load says why in Settings and in a notice', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const bundles = {
      'needs-vm': "require('vm'); module.exports = class extends require('obsidian').Plugin {};",
      'throws-onload': "module.exports = class extends require('obsidian').Plugin { onload() { throw new TypeError('boom <img src=x onerror=alert(1)>\\nsecond line'); } };",
      'rejects-object': "module.exports = class extends require('obsidian').Plugin { async onload() { throw { code: 'Io', message: 'No such file or directory (os error 2)' }; } };",
      'no-class': 'module.exports = 42;',
      'works': "module.exports = class extends require('obsidian').Plugin { onload() {} };",
    };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      if (cmd === 'prepare_trusted_plugin') {
        const id = args.pluginId;
        return _preparedPlugin({ code: bundles[id], manifest: { id, name: 'Name of ' + id, version: '1.0.0' } });
      }
      return null;
    } } };
    const toasts = [];
    window.showToast = msg => toasts.push(msg);
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/v');
    const dirs = Object.keys(bundles).map(id => ({ id, dir: '.jasper/plugins/' + id }));
    await window._loadPlugins(dirs, app);

    const errors = Object.fromEntries(Object.keys(bundles).map(id => [id, window._pluginLoadError(id)]));
    const badge = id => {
      const host = document.createElement('div');
      host.innerHTML = _renderCommunityPluginRow({ id, name: id }, true, { trust_status: 'trusted' });
      const el = host.querySelector('.plugin-load-error');
      return el ? { text: el.textContent, injected: !!host.querySelector('img') } : null;
    };
    const badges = Object.fromEntries(Object.keys(bundles).map(id => [id, badge(id)]));
    // A plugin the user turned off shows no failure.
    const host = document.createElement('div');
    host.innerHTML = _renderCommunityPluginRow({ id: 'needs-vm' }, false, { trust_status: 'trusted' });
    const disabledBadge = !!host.querySelector('.plugin-load-error');

    // Loading the same set again does not repeat the notice.
    await window._loadPlugins(dirs, app);
    const toastsAfterRetry = toasts.length;
    await window._unloadAllPlugins(app);
    return {
      loaded: window._loadedPluginIds(),
      errors, badges, disabledBadge, toasts, toastsAfterRetry,
      clearedOnUnload: window._pluginLoadError('needs-vm'),
    };
  });

  expect(r.errors['works']).toBeNull();
  expect(r.errors['needs-vm']).toMatchObject({ stage: 'eval', module: 'vm', name: 'Name of needs-vm' });
  expect(r.errors['throws-onload']).toMatchObject({ stage: 'onload', message: 'TypeError: boom <img src=x onerror=alert(1)>' });
  expect(r.errors['rejects-object']).toMatchObject({ stage: 'onload', message: 'No such file or directory (os error 2)' });
  expect(r.errors['no-class']).toMatchObject({ stage: 'export' });

  expect(r.badges['works']).toBeNull();
  expect(r.badges['needs-vm'].text).toBe('Failed to load: it needs the Node.js module "vm", which Jasper does not provide.');
  expect(r.badges['throws-onload']).toEqual({ text: 'Failed to load: TypeError: boom <img src=x onerror=alert(1)>', injected: false });
  expect(r.badges['rejects-object'].text).toBe('Failed to load: No such file or directory (os error 2)');
  expect(r.badges['no-class'].text).toBe('Failed to load: main.js does not export a plugin.');
  expect(r.disabledBadge).toBe(false);

  expect(r.toasts).toEqual([
    'Community plugin(s) failed to load: Name of needs-vm, Name of no-class, Name of rejects-object, Name of throws-onload. See Settings → Community Plugins for the reason.',
  ]);
  expect(r.toastsAfterRetry).toBe(1);
  expect(r.clearedOnUnload).toBeNull();
});

// Obsidian's manifest.dir is `<configDir>/plugins/<id>` and plugins join it
// into vault.adapter paths; an absolute dir made those writes fail with an Io
// "No such file or directory" (QuickAdd settings migration, 2026-12-18).
test('plugins see a vault-relative manifest.dir; Jasper reads files from the real folder', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const calls = [];
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      calls.push([cmd, args?.dir ?? args?.pluginId]);
      if (cmd === 'prepare_trusted_plugin') {
        return _preparedPlugin({
          code: "module.exports = class extends require('obsidian').Plugin { async onload() { window.__seenDir = this.manifest.dir; await this.loadData(); await this.saveData({ a: 1 }); } };",
          manifest: { id: 'dir-probe', name: 'Dir probe', dir: '' },
        });
      }
      return null;
    } } };
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/abs/vault');
    await window._loadPlugins([{ id: 'dir-probe', dir: '/abs/vault/.jasper/plugins/dir-probe' }], app);
    if (typeof api !== 'undefined' && api.waitForPendingWrites) await api.waitForPendingWrites();
    return { seen: window.__seenDir, calls: calls.filter(c => c[0] !== 'prepare_trusted_plugin'), error: window._pluginLoadError('dir-probe') };
  });
  expect(r.error).toBeNull();
  expect(r.seen).toBe('.jasper/plugins/dir-probe');
  const abs = '/abs/vault/.jasper/plugins/dir-probe';
  expect(r.calls).toEqual(expect.arrayContaining([
    ['read_plugin_file', abs], // styles.css from loadCSS
    ['read_plugin_data', abs],
    ['write_plugin_data', abs],
  ]));
  // plugin_secrets_load (app.secretStorage preload) takes no plugin dir.
  expect(r.calls.filter(c => c[0] !== 'plugin_secrets_load').every(c => c[1] === abs)).toBe(true);
});

// Importer calls `window.require("node:crypto")` at eval (2026-12-18 corpus).
// `crypto` is now provided (a Web Crypto subset); its next call,
// `node:original-fs`, still fails. While main.js is first evaluated,
// window.require is that plugin's own restricted require, and only then: it
// is put back afterwards, even when the eval throws, so no later code (or
// later plugin) can reach it.
test('window.require is the plugin\'s own require, only while main.js is evaluated', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(async () => {
    const plugin = "module.exports = class extends require('obsidian').Plugin {};";
    const bundles = {
      'importer-like': 'window.require("node:crypto").randomUUID();\nwindow.require("node:original-fs");\n' + plugin,
      'cap-a': 'window.__capA = { same: window.require === require, viaGlobal: global.require === require, fn: window.require };\n'
        + "module.exports = class extends require('obsidian').Plugin { onload() { window.__capAOnload = 'require' in window; } };",
      'cap-b': 'window.__capB = { same: window.require === require, isA: window.require === window.__capA.fn };\n' + plugin,
      'eval-throws': 'window.__capThrow = window.require === require; throw new Error("eval boom");',
      'sentinel': 'window.__capSentinel = window.require === require;\n' + plugin,
    };
    window.__TAURI__ = { core: { invoke: async (cmd, args) => {
      if (cmd === 'prepare_trusted_plugin') {
        const id = args.pluginId;
        return _preparedPlugin({ code: bundles[id], manifest: { id, name: id, version: '1.0.0' } });
      }
      return null;
    } } };
    window.showToast = () => {};
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/v');
    const load = ids => window._loadPlugins(ids.map(id => ({ id, dir: '.jasper/plugins/' + id })), app);

    const out = { before: 'require' in window };
    await load(['importer-like', 'cap-a', 'cap-b']);
    out.afterLoad = 'require' in window;
    await load(['eval-throws']);
    out.afterThrow = 'require' in window;
    const sentinel = () => 'not the plugin require';
    window.require = sentinel;
    await load(['sentinel']);
    out.sentinelRestored = window.require === sentinel;
    delete window.require;

    const a = window.__capA || {};
    let leaked;
    try { a.fn('vm'); leaked = 'no throw'; } catch (e) { leaked = e.code; }
    return {
      ...out,
      importer: window._pluginLoadError('importer-like'),
      throwErr: window._pluginLoadError('eval-throws'),
      a: { same: a.same, viaGlobal: a.viaGlobal },
      b: window.__capB,
      atOnload: window.__capAOnload,
      duringThrow: window.__capThrow,
      duringSentinel: window.__capSentinel,
      capturedStillRestricted: leaked,
      // Each plugin has its own module object over the shared classes.
      capturedObsidian: typeof a.fn === 'function' && a.fn('obsidian') === a.fn('obsidian')
        && a.fn('obsidian').Plugin === window.__obsidianModule.Plugin,
    };
  });
  expect(r.before).toBe(false);
  expect(r.afterLoad).toBe(false);
  expect(r.afterThrow).toBe(false);
  expect(r.sentinelRestored).toBe(true);
  expect(r.importer).toMatchObject({ stage: 'eval', module: 'node:original-fs' });
  expect(r.throwErr).toMatchObject({ stage: 'eval', message: 'Error: eval boom' });
  expect(r.a).toEqual({ same: true, viaGlobal: true });
  expect(r.b).toEqual({ same: true, isA: false });
  expect(r.atOnload).toBe(false);
  expect(r.duringThrow).toBe(true);
  expect(r.duringSentinel).toBe(true);
  expect(r.capturedStillRestricted).toBe('JASPER_UNSUPPORTED_MODULE');
  expect(r.capturedObsidian).toBe(true);
});

test('a long toast wraps inside its box and a short one stays on one line', async ({ page }) => {
  await page.goto('/index.html');
  const r = await page.evaluate(() => {
    const t = document.getElementById('toast');
    const measure = (text) => {
      t.textContent = text;
      return { over: t.scrollWidth - t.clientWidth, w: t.offsetWidth, h: t.offsetHeight };
    };
    const short = measure('Saved');
    const long = measure(I18n.t('notice.plugins_failed_to_load', { names: 'Git, Importer, Claudian' }));
    return { shortOver: short.over, longOver: long.over, taller: long.h > short.h, narrow: short.w < 120 };
  });
  expect(r).toEqual({ shortOver: 0, longOver: 0, taller: true, narrow: true });
});

test('a worker approval cannot fall back to page execution', async ({ page }) => {
  await page.goto('/index.html');
  const ran = await page.evaluate(async () => {
    window.__jasperLaunchWorkerPlugin = undefined;
    window.__TAURI__ = { core: { invoke: async cmd => cmd === 'prepare_trusted_plugin'
      ? _preparedPlugin({ code: 'window.__ranInPage = true;', manifest: { id: 'test', jasper: { runtime: 'worker' } } })
      : null } };
    const app = window.__pluginApp = new window.__obsidianModule.App();
    app._syncFromJasper('v', [], '', '/v');
    await window._loadPlugins([{ id: 'test', dir: '.jasper/plugins/test' }], app);
    return [!!window.__ranInPage, window._pluginLoadError('test')?.message];
  });
  expect(ran).toEqual([false, 'Error: The isolated plugin runtime is unavailable.']);
});
