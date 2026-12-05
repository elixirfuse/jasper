// Community Plugins panel headless acceptance test (EH-0003 follow-on).
// Verifies the panel renders real plugins from api.listPlugins() with the
// author read from each manifest (fallback to "Jasper Developer"), reflects
// the enabled-ids list, and shows an empty state when none are installed.
//
// The HTML page at tests/community-plugins-headless.html stubs
// window.__TAURI__.core.invoke and drives _initCommunityPluginsPanel()
// directly, setting window.__TEST_RESULT__ = 'PASS' | 'FAIL'.

const { test, expect } = require('@playwright/test');

test.describe('Community Plugins panel — headless acceptance', () => {
  test('renders real plugins, author from manifest, empty state', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => {
      pageErrors.push(err.message);
    });

    await page.goto('/tests/community-plugins-headless.html');

    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 10_000 }
    );

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }

    if (consoleErrors.length > 0 || pageErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
      console.log('  Page errors:', pageErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
