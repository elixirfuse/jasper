// Headless Playwright acceptance test for editor top-toolbar spacing,
// inline-title to leading-heading spacing, Edit <-> Reading alignment parity,
// and square task checkboxes.

const { test, expect } = require('@playwright/test');

test.describe('editor toolbar spacing — headless acceptance', () => {
  test('top toolbar gap, leading heading spacing, alignment parity, and square checkboxes pass', async ({ page }) => {
    const pageErrors = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/tests/editor-toolbar-spacing-headless.html');
    await page.waitForFunction(() => window.__TEST_RESULT__ !== undefined, null, { timeout: 10000 });

    const result = await page.evaluate(() => ({
      status: window.__TEST_RESULT__,
      failures: window.__TEST_FAILURES__,
      details: window.__TEST_DETAILS__,
    }));

    for (const d of result.details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }

    expect(pageErrors).toEqual([]);
    expect(result.failures).toBe(0);
    expect(result.status).toBe('PASS');
  });
});
