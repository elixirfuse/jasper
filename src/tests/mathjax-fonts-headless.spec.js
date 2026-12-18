// MathJax CHTML fonts must be vendored and load from 'self' (mathjax-fonts-headless.html).
// Missing, they fell back to system fonts and left MJX faces in error/loading in the webview.
const fs = require('fs');
const path = require('path');
const { test, expect } = require('@playwright/test');

const VENDOR = path.join(__dirname, '..', 'vendor');

test('every font file mathjax.min.js references is vendored', () => {
  const bundle = fs.readFileSync(path.join(VENDOR, 'mathjax.min.js'), 'utf8');
  const wanted = [...new Set([...bundle.matchAll(/%%URL%%\/([\w-]+\.woff)/g)].map((m) => m[1]))];
  expect(wanted.length).toBeGreaterThan(0);
  const have = new Set(fs.readdirSync(path.join(VENDOR, 'mathjax-fonts', 'woff-v2')));
  expect(wanted.filter((f) => !have.has(f))).toEqual([]);
});

test('MathJax loads its TeX fonts from the vendored folder', async ({ page }) => {
  const fontResponses = [];
  page.on('response', (r) => {
    if (r.url().endsWith('.woff')) fontResponses.push({ url: r.url(), status: r.status(), type: r.headers()['content-type'] || '' });
  });
  await page.goto('/tests/mathjax-fonts-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 20_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
  expect(fontResponses.length).toBeGreaterThan(0);
  for (const r of fontResponses) {
    expect(r.url).toContain('/vendor/mathjax-fonts/woff-v2/');
    expect(r.status).toBe(200);
    expect(r.type).not.toContain('text/html');
  }
});
