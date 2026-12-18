// Plugin widgets in Live Preview found by syntax node (Dataview inline
// queries). The page evaluates a cut-down copy of Dataview's inlinePlugin
// through the real plugin loader against the real editor bundle; see the
// fixture header.
const { test, expect } = require('@playwright/test');

test.describe('Plugin Live Preview inline widgets — headless', () => {
  test('Dataview-style inline queries render in Live Preview through the sanitizer', async ({ page }) => {
    const errors = [];
    page.on('console', msg => { if (msg.type() === 'error') errors.push(msg.text()); });
    page.on('pageerror', err => errors.push('PAGEERROR: ' + err.message));

    await page.goto('/tests/plugin-lp-inline-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 15_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    expect(errors, JSON.stringify(errors)).toEqual([]);
    expect(result, details.filter(d => !d.pass).map(d => d.label).join('; ')).toBe('PASS');
  });
});
