const { test, expect } = require('@playwright/test');

test.describe('Tier 1 plugin compatibility & safety — headless acceptance', () => {
  test('Settings safety, MetadataCache, Workspace, Views, SuggestModal, Menu, Lucide icons', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => pageErrors.push(err.message));

    await page.goto('/tests/plugins-tier1-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    expect(consoleErrors, `consoleErrors=${JSON.stringify(consoleErrors)}`).toEqual([]);
    expect(pageErrors, `pageErrors=${JSON.stringify(pageErrors)}`).toEqual([]);
    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
