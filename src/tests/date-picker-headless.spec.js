// Date / datetime property picker headless test (date-picker-headless.html).
// Covers: picker opens for types.json date/datetime props only, first-day-of-
// week column order, keyboard navigation, ISO write via the stubbed
// set_frontmatter_property invoke, Date format display, 24-hour toggle.
//
// RESIDUAL (manual, Tauri runtime-only): the write round-trips through the
// real metadata cache and the panel re-renders from disk.

const { test, expect } = require('@playwright/test');

test.describe('date picker — headless acceptance', () => {
  test('picker opens, navigates, and writes ISO values', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/date-picker-headless.html');

    // Wait until the async test suite signals completion.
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
