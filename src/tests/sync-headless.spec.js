// Sync and version history headless test. Coverage + manual residuals are
// listed in sync-headless.html's header comment.

const { test, expect } = require('@playwright/test');

test.describe('sync — headless', () => {
  test('status, menu, log, deleted files, settings, version history', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });
    page.on('pageerror', err => consoleErrors.push(String(err)));

    // The fixture places versions hours before now and expects them under
    // "Today", which is wrong just after midnight. Pin the clock to midday.
    await page.clock.setFixedTime(new Date(2026, 5, 15, 12));
    await page.goto('/tests/sync-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });
});
