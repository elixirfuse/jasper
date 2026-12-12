// Settings persistence headless test (per-vault config, EH-0015).
// Runs settings-headless.html against a mock window.__TAURI__ and checks that:
//   - applySettingsToDom sets --accent and --font-size-editor CSS vars
//   - accent/font-size/attachment/delete-mode controls call set_vault_config
//   - a non-accent color input does not touch accent_color
//   - _persistSettings only sends set_settings once settings were loaded
//   - the types.json registry round-trips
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
