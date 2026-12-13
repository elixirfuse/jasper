// Order regression test: the `.jasper/*` setters (bookmarks, plugin enable
// lists, snippets, publish config, plugin data) are chained per file by
// `_serialWrite` (api/api.js), so two calls in a row reach the backend in the
// order they were made, and `api.waitForPendingWrites` (what a vault switch
// waits on) covers them.
//
// The HTML page at tests/serial-setters-headless.html loads the real api
// files with an `invoke` stub that settles only when the test says so, and
// sets window.__TEST_RESULT__.
//
// RESIDUAL (manual, runtime-only): in `cargo tauri dev`, a plugin that calls
// saveData() in onunload, followed by a vault switch, writes its data.json
// into the OLD vault.

const { test, expect } = require('@playwright/test');

test.describe('API: serial .jasper setters', () => {
  test('calls for one file are sent one at a time, in call order', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => consoleErrors.push('PAGEERROR: ' + err.message));

    await page.goto('/tests/serial-setters-headless.html');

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
    if (consoleErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
