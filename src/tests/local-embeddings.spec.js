// The embedding model that ships for Smart Connections: its worker imports
// Transformers.js from a CDN, and Jasper hands it local files instead. Real
// engine and real model, under the app's CSP narrowed to 'wasm-unsafe-eval'.
const fs = require('fs');
const path = require('path');
const { test, expect } = require('@playwright/test');

const CONF = path.join(__dirname, '..', '..', 'src-tauri', 'tauri.conf.json');
const csp = JSON.parse(fs.readFileSync(CONF, 'utf8')).app.security.csp
  .replace("'unsafe-eval'", "'wasm-unsafe-eval'");

// What the plugin's worker does with the library (smart-connections 4.7.2).
const WORKER = `const url = 'https://cdn.jsdelivr.net/npm/@huggingface/transformers@4.2.0';
globalThis.process = undefined;
onmessage = async ({ data: { model, texts } }) => {
  try {
    const { env, pipeline } = await import(url);
    env.allowLocalModels = false;
    env.useBrowserCache = true;
    const embed = await pipeline('feature-extraction', model, { device: 'wasm', dtype: 'auto' });
    const out = await embed(texts, { pooling: 'mean', normalize: true });
    postMessage({ gpu: !!navigator.gpu, cached: env.useBrowserCache, vecs: texts.map((_, i) => [...out[i].data]) });
  } catch (e) { postMessage({ error: e.message }); }
};`;

test.beforeEach(async ({ page }) => {
  await page.addInitScript({ path: require.resolve('./plugin-script-helper.js') });
  await page.route('**/index.html', async route => {
    const response = await route.fetch();
    await route.fulfill({ response, headers: { ...response.headers(), 'content-security-policy': csp } });
  });
});

// Starts the worker the way the plugin does, with the `Blob` its code gets.
const embed = (page, id, model) => page.evaluate(async ({ id, model, WORKER }) => {
  const PluginBlob = window.__jasperPluginGlobal(id, 'Blob') || Blob;
  const url = URL.createObjectURL(new PluginBlob([WORKER], { type: 'text/javascript' }));
  const worker = new Worker(url, { type: 'module' });
  const texts = ['The cat sat on the mat', 'A kitten rests on a rug', 'Quarterly tax report'];
  const answer = await new Promise(resolve => {
    worker.onmessage = e => resolve(e.data);
    worker.postMessage({ model, texts });
  });
  worker.terminate();
  if (answer.error) return { error: answer.error };
  const cos = (a, b) => a.reduce((sum, x, i) => sum + x * b[i], 0);
  const [cat, kitten, tax] = answer.vecs;
  return { ...answer, vecs: undefined, dims: cat.length, near: cos(cat, kitten), far: cos(cat, tax) };
}, { id, model, WORKER });

test('Smart Connections embeds text with the bundled model and no network', async ({ page }) => {
  const remote = [];
  page.on('request', r => { if (r.url().startsWith('https:')) remote.push(r.url()); });
  await page.goto('/index.html');
  const seen = await embed(page, 'smart-connections', 'TaylorAI/bge-micro-v2');
  expect(seen).toMatchObject({ gpu: false, cached: false, dims: 384 });
  expect(seen.near).toBeGreaterThan(seen.far + 0.2);
  expect(remote).toEqual([]);
});

test('another model is refused by name', async ({ page }) => {
  await page.goto('/index.html');
  expect((await embed(page, 'smart-connections', 'Snowflake/snowflake-arctic-embed-xs')).error)
    .toContain('Jasper includes only the embedding model TaylorAI/bge-micro-v2');
});

test('other plugins keep the page\'s Blob, and the CDN stays refused for them', async ({ page }) => {
  await page.goto('/index.html');
  expect((await embed(page, 'other', 'TaylorAI/bge-micro-v2')).error).toBeTruthy();
  const seen = await page.evaluate(() => [
    _evalPlugin('module.exports = Blob;', 'other', 'd', null) === Blob,
    _evalPlugin('module.exports = Blob;', 'smart-connections', 'd', null) === Blob,
    // A bundle may declare the name itself.
    _evalPlugin('const Blob = 7; module.exports = { n: Blob };', 'other', 'd', null).n,
  ]).catch(e => e.message);
  expect(seen).toEqual([true, false, 7]);
});
