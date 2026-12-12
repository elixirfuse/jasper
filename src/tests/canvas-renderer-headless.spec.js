const { test, expect } = require('@playwright/test');

test.describe('Obsidian-parity canvas node renderer — headless acceptance', () => {
  test('renders all node/edge types, preserves compatibility, and handles interactions', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/canvas-renderer-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 15_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(consoleErrors).toEqual([]);
    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
