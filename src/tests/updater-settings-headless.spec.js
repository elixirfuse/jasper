// Headless acceptance test: updater wiring, disable_gpu gating, and hidden frame setting.

const { test, expect } = require('@playwright/test');

test('updater, disable_gpu, and hidden frame settings — headless acceptance', async ({ page }) => {
  const consoleErrors = [];
  page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
  page.on('pageerror', err => consoleErrors.push(String(err)));

  await page.goto('/tests/updater-settings-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

  const result = await page.evaluate(() => window.__TEST_RESULT__);
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);
  for (const d of details) {
    console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
  }
  expect(consoleErrors, consoleErrors.join('\n')).toEqual([]);
  expect(result, `${failures} assertion(s) failed`).toBe('PASS');
});
