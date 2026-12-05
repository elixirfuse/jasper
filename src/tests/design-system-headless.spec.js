// Headless Playwright acceptance test for the standardized Jasper design system.
// Verifies token resolution across all 4 built-in theme/scheme variants,
// light-mode surface parity, dynamic accent color propagation, CodeMirror
// light-mode contrast, pseudo-element font resolution, radius hierarchy, and
// search placeholder i18n wiring.

const { test, expect } = require('@playwright/test');

test.describe('design system standardization — headless acceptance', () => {
  test('tokens, light mode surfaces, dynamic accent, editor contrast, and radii pass', async ({ page }) => {
    const pageErrors = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/tests/design-system-headless.html');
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
