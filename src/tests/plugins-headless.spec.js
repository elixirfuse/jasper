// EH-0003 headless acceptance test — Component/Plugin base classes (plugins.js).
// Covers: load()/onload() idempotence, unload() draining register()-queued
// teardowns in REVERSE (LIFO) order, addChild() children unloading in reverse
// order ahead of the parent's own teardown, unload() idempotence,
// registerDomEvent()'s auto-removeEventListener participating in the same
// reverse-order drain, and a throwing teardown not blocking earlier-queued
// teardowns from still running.
//
// The HTML page at tests/plugins-headless.html loads plugins.js standalone
// and drives Component/Plugin directly, setting
// window.__TEST_RESULT__ = 'PASS' | 'FAIL'.
//
// RESIDUAL (manual, live-app only): enabling a real plugin folder in
// cargo tauri dev and confirming onload() fires end-to-end through the
// discovery scan (src-tauri/src/plugins.rs) + eval loader — the loader
// itself is explicit follow-on work per the EH-0003 card, so there is
// nothing wired yet for that path to drive headlessly.

const { test, expect } = require('@playwright/test');

test.describe('EH-0003 plugin system — headless acceptance', () => {
  test('Component load/unload lifecycle, reverse-order teardown, addChild, idempotence', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => {
      pageErrors.push(err.message);
    });

    await page.goto('/tests/plugins-headless.html');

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
