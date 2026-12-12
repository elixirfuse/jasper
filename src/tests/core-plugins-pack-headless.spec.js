const { test, expect } = require('@playwright/test');

test.describe('Core plugins pack (Note Composer / Unique Note / Random Note / Web Viewer) — headless', () => {
  test('unit and integration checks pass without console errors', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => consoleErrors.push(err.message));

    await page.goto('/tests/core-plugins-pack-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const { result, failures, details } = await page.evaluate(() => ({
      result: window.__TEST_RESULT__,
      failures: window.__TEST_FAILURES__,
      details: window.__TEST_DETAILS__,
    }));

    for (const d of details) {
      if (!d.pass) console.log('FAIL:', d.label, d.detail);
    }

    expect(consoleErrors).toEqual([]);
    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });
});
