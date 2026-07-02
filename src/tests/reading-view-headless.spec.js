// EH-0008 headless acceptance test — reading view toggle
// Covers acceptance item 2: headless toggle roundtrip verified via
// Playwright + mock window.__TAURI__ feeding render_markdown's HTML.
//
// The HTML page at tests/reading-view-headless.html:
//   - Stubs window.__TAURI__.core.invoke('render_markdown') to return known HTML.
//   - Calls toggleReadingView(), asserts the editor body swaps to rendered HTML.
//   - Calls toggleReadingView() again, asserts the raw editor body is restored.
//   - Asserts toggling a pathless tab is a no-op.
//   - Sets window.__TEST_RESULT__ = 'PASS' | 'FAIL' and window.__TEST_DETAILS__.
//
// RESIDUAL (manual, macOS runtime-only): live toggle roundtrip in the real app.

const { test, expect } = require('@playwright/test');

test.describe('EH-0008 reading view — headless acceptance', () => {
  test('toggle ON injects rendered HTML; toggle OFF restores editor body; pathless tab is no-op', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/reading-view-headless.html');

    // Wait until the async test suite signals completion.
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
