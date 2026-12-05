// Fast workspace-first startup — headless acceptance.
// The page (tests/startup-headless.html) drives the real bootOpenVault +
// index-status listener (core/startup.js) against a stubbed invoke whose
// open_vault promise is held open, then sets window.__TEST_RESULT__.

const { test, expect } = require('@playwright/test');

test.describe('fast startup — snapshot pre-paint + index status', () => {
  test('chrome before open, progress indicator, reconcile, failure path', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/startup-headless.html');
    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const result  = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);
    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
