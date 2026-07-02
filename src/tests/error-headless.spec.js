// EH-0012 headless acceptance test — error surfacing (toast/dialog) + confirm-gate
// Covers acceptance items 1 and 2:
//   1. Triggering a failing command (read missing file) shows a human-readable toast,
//      not an unhandled rejection or raw panic string.
//   2. Confirm-gate logic: with confirmNeeded=true a delete action shows the
//      confirmation surface and only invokes deleteEntry after confirm; asserts
//      no delete invoke when cancelled.
//
// RESIDUAL (manual, macOS runtime-only): the native tauri-plugin-dialog confirm
// appears and the real file is destroyed only after confirming.

const { test, expect } = require('@playwright/test');

test.describe('EH-0012 error surfacing + confirm-gate — headless acceptance', () => {
  test('toast for failing command; confirm-gate logic (show/confirm/cancel/bypass)', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/error-headless.html');

    // The test page runs async logic; wait until __TEST_RESULT__ is set.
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
