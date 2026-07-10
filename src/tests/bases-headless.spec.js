// EH-0008 headless bases-view test — frontend consumer of the backend
// query_base command (bases_view.js).
// Covers:
//   Acceptance: a stubbed query_base response renders a filtered <table>
//     (columns + rows) into the .base tab's view, a row click opens the
//     matched file, and the empty/error states render correctly instead of
//     a blank pane.
//
// RESIDUAL (manual, macOS runtime-only): opening a real .base file in
// cargo tauri dev renders a live filtered table view end-to-end.

const { test, expect } = require('@playwright/test');

test.describe('EH-0008 bases view — headless acceptance', () => {
  test('query_base response renders a filtered table, row-click opens the file, empty/error/stale states render correctly', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/bases-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 15_000 }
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
