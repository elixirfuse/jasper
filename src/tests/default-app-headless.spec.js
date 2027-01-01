// Headless acceptance test: Settings > General > Default app.

const { test, expect } = require('@playwright/test');

test('default app row: state, request, refusal and per-system hints', async ({ page }) => {
  const consoleErrors = [];
  page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
  page.on('pageerror', err => consoleErrors.push(String(err)));

  await page.goto('/tests/default-app-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

  const failed = await page.evaluate(() => window.__TEST_DETAILS__.filter(d => !d.pass));
  expect(failed).toEqual([]);
  expect(consoleErrors, consoleErrors.join('\n')).toEqual([]);
});
