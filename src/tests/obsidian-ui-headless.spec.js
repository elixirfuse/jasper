// Security headless test — the Obsidian shim's setIcon() SVG innerHTML sink.
// A plugin registers icons via addIcon(id, svg); setIcon(el, id) writes that
// SVG to el.innerHTML. Plugins run at full privilege, but a plugin that
// forwards untrusted vault text into an icon SVG must not create a live XSS
// sink — setIcon sanitizes with DOMPurify's SVG profile before injection
// (§8 defense-in-depth, same "sanitize at the sink" contract as reading_view).
//
// The HTML page loads vendor/purify.min.js + js/obsidian/ui.js standalone,
// drives addIcon/setIcon, and sets window.__TEST_RESULT__ = 'PASS' | 'FAIL'.

const { test, expect } = require('@playwright/test');

test.describe('Obsidian shim setIcon — SVG sanitize at innerHTML sink', () => {
  test('strips <script>/onload from plugin SVG, keeps benign icon', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
    page.on('pageerror', err => { pageErrors.push(err.message); });

    await page.goto('/tests/obsidian-ui-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }

    if (consoleErrors.length > 0 || pageErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
      console.log('  Page errors:', pageErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
