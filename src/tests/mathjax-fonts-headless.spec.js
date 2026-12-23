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

// MathJax keeps labels and typeset nodes in one document for the whole session.
test('a labelled equation renders every time, and rendered math is not kept', async ({ page }) => {
  await page.goto('/tests/mathjax-fonts-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 20_000 });
  await page.evaluate(() => { window.__tracked = () => [...window.MathJax.startup.document.math].length; });
  const reading = await page.evaluate(async () => {
    const c = document.getElementById('c');
    const out = [];
    for (let i = 0; i < 3; i++) {
      c.innerHTML = '<span class="math math-display">\\begin{equation}\\label{q} a=b\\end{equation}</span>';
      await window.__mathjaxPP.run(c);
      out.push([c.querySelectorAll('mjx-container').length, c.querySelectorAll('[data-mjx-error]').length, window.__tracked()]);
    }
    return out;
  });
  expect(reading).toEqual([[1, 0, 0], [1, 0, 0], [1, 0, 0]]);

  // The editing view typesets a fresh widget on every edit of the block.
  await page.addScriptTag({ url: '/vendor/cm-editor.bundle.js' });
  const live = await page.evaluate(async () => {
    const host = document.body.appendChild(document.createElement('div'));
    const ed = JasperEditor.create(host, { initialDoc: 'x\n\n$$\n\\begin{equation}\\label{q} a=b\\end{equation}\n$$\n\ny', mode: 'live' });
    const out = [];
    for (let i = 0; i < 3; i++) {
      const v = ed._view();
      v.dispatch({ changes: { from: v.state.doc.toString().indexOf('a=b'), insert: 'c' } });
      await new Promise(r => setTimeout(r, 200));
      out.push([host.querySelectorAll('mjx-container').length, host.querySelectorAll('[data-mjx-error]').length, window.__tracked()]);
    }
    return out;
  });
  expect(live).toEqual([[1, 0, 0], [1, 0, 0], [1, 0, 0]]);
});
