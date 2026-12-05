// Searchable settings + keyboard navigation + Interface panel (headless).
// Covers: cross-panel search filtering, Cmd/Ctrl+F focus, Escape (clear then
// close), Up/Down nav between panels and through results, Enter jump.
//
// RESIDUAL (manual, live `cargo tauri dev`): the same flows in the real
// webview, including the global events.js Escape path and nav clicks.

const { test, expect } = require('@playwright/test');

test('settings search + keyboard navigation — headless acceptance', async ({ page }) => {
  const consoleErrors = [];
  page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
  page.on('pageerror', err => consoleErrors.push(String(err)));

  await page.goto('/tests/settings-search-headless.html');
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
