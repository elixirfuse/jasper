const { test, expect } = require('@playwright/test');

test.describe('Canvas Tier 1-3 Obsidian-parity features — headless acceptance', () => {
  test('verifies editing, wheel, groups, export, culling, arrange, edges, clipboard, drop & persistence', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/canvas-parity-headless.html');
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
