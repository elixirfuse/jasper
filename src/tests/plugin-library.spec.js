// d3 for Smart Connections: the plugin draws its graph with `window.d3` and
// otherwise imports it from a CDN, which the CSP refuses.
const { test, expect } = require('@playwright/test');

test.beforeEach(({ page }) => page.addInitScript({ path: require.resolve('./plugin-script-helper.js') }));

// The way the plugin looks for it (smart-connections 4.7.2, `load_d3`), then
// the parts of d3 its graph uses, on a real element.
const CODE = `const { Plugin } = require('obsidian');
const g = typeof activeWindow !== 'undefined' ? activeWindow : window;
window.__atLoad = g.d3 ? g.d3.version : null;
module.exports = class extends Plugin { onload() {
  if (!g.d3) return;
  const nodes = [{ id: 'a' }, { id: 'b' }];
  const svg = g.d3.select(document.body).append('svg').attr('id', 'probe-graph');
  g.d3.forceSimulation(nodes).force('charge', g.d3.forceManyBody()).stop().tick(5);
  svg.selectAll('circle').data(nodes).join('circle').attr('cx', d => d.x);
} };`;

const load = (page, id) => page.evaluate(async ({ id, code }) => {
  window.__TAURI__ = { core: { invoke: async cmd => (cmd === 'prepare_trusted_plugin'
    ? _preparedPlugin({ code, manifest: { id, name: id, version: '1.0.0' } }) : null) } };
  const app = window.__pluginApp = new window.__obsidianModule.App();
  app._syncFromJasper('v', [], '', '/v');
  await window._loadPlugins([{ id, dir: '.jasper/plugins/' + id }], app);
  return {
    loaded: _loadedPlugins.has(id),
    atLoad: window.__atLoad,
    circles: [...document.querySelectorAll('#probe-graph circle')].filter(c => Number.isFinite(+c.getAttribute('cx'))).length,
  };
}, { id, code: CODE });

test('Smart Connections finds a local d3 before its code runs', async ({ page }) => {
  const remote = [];
  page.on('request', r => { if (/^https/.test(r.url())) remote.push(r.url()); });
  await page.goto('/index.html');
  expect(await load(page, 'smart-connections')).toEqual({ loaded: true, atLoad: '7.9.2', circles: 2 });
  expect(remote).toEqual([]);
});

test('no other plugin loads d3', async ({ page }) => {
  await page.goto('/index.html');
  expect(await load(page, 'other')).toEqual({ loaded: true, atLoad: null, circles: 0 });
  expect(await page.evaluate(() => 'd3' in window)).toBe(false);
});

test('a missing d3 costs the graph, not the plugin', async ({ page }) => {
  await page.route('**/vendor/d3.min.js', r => r.abort());
  await page.goto('/index.html');
  expect(await load(page, 'smart-connections')).toMatchObject({ loaded: true, atLoad: null });
});
