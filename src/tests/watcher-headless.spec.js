// EH-0007 headless acceptance tests — vault filesystem watcher
// Covers acceptance items 1 (listener/render path) and 3 (conflict signal).
// Acceptance item 2 (debounce coalescing) is tested in the Rust cargo test suite.
//
// The HTML page at tests/watcher-headless.html:
//   - Stubs window.__TAURI__ with a fake event.listen that captures the callback.
//   - Fires synthetic vault://changed-batch events, checks DOM mutations and
//     that a batch of N paths reloads the tree exactly once.
//   - Fires a conflict event for a dirty tab and asserts a toast, not a silent overwrite.
//   - Sets window.__TEST_RESULT__ = 'PASS' | 'FAIL' and window.__TEST_DETAILS__.
//
// This spec simply loads the page, waits for the tests to finish, and asserts PASS.

const { test, expect } = require('@playwright/test');

test.describe('EH-0007 vault watcher — headless acceptance', () => {
  test('listener registration, render-path update, and conflict-signal', async ({ page }) => {
    // Capture JS console errors so they appear in test output on failure.
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/watcher-headless.html');

    // The test page runs async logic; wait until __TEST_RESULT__ is set.
    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const result  = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    // Print individual assertion results for easier debugging.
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
