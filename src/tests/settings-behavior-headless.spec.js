// Settings with real behavior (settings-behavior-headless.html): link format,
// new-note folder, rename link prompt, layout flags, default file mode.
const { test, expect } = require('@playwright/test');

test.describe('Settings behavior', () => {
  test('files, interface, and layout settings drive behavior', async ({ page }) => {
    page.on('pageerror', e => console.log('  pageerror:', e.message));
    await page.goto('/tests/settings-behavior-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
    expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');

  });
});

