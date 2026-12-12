// Headless acceptance checks for Export modal, PDF export, context menus,
// state resets, and 16-language localization parity.

const { test, expect } = require('@playwright/test');

test.describe('export & pdf — headless', () => {
  test('export formats, scopes, progress, PDF, context menus, and 16-language parity', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });

    await page.goto('/tests/export-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);

    for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });
});
