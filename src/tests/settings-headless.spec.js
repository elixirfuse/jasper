// EH-0009 headless acceptance test — settings persistence
// Covers acceptance item 1: headless logic + Playwright + mock window.__TAURI__
// verifying that:
//   - applySettingsToDom sets --accent and --font-size CSS vars on init
//   - A change event on the color input updates state.settings and calls api.setSettings
//   - A change event on the font-size slider updates state.settings and calls api.setSettings
//   - _persistSettings is a no-op when state.settings is null
//
// RESIDUAL (manual, macOS runtime-only): change accent/font in the real app, restart,
// values applied on first paint.

const { test, expect } = require('@playwright/test');

test.describe('EH-0009 settings persistence — headless acceptance', () => {
  test('applySettingsToDom sets CSS vars; change events persist via api.setSettings', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/settings-headless.html');

    // Wait until the async test suite signals completion.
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

    if (consoleErrors.length > 0) {
      console.log('  Console errors:', consoleErrors);
    }

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
