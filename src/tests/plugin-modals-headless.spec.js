// Headless Playwright acceptance test for Obsidian plugin modals, checkboxes,
// buttons, prose typography, Setting class hooks, Light Mode, and Escape stacking.

const { test, expect } = require('@playwright/test');

test.describe('plugin modals — headless acceptance', () => {
  test('SyncAlgoV3Modal, ConfirmationModal, SuggestModal, Setting, Light Mode, and Escape stacking pass', async ({ page }) => {
    const pageErrors = [];
    page.on('pageerror', (err) => pageErrors.push(err.message));

    await page.goto('/tests/plugin-modals-headless.html');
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
