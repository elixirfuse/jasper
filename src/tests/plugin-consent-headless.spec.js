// Plugin consent-gate headless test (Critical #1, 2026-07-10) — the pure
// _selectEnabledPlugins partition (plugin_loader.js) that _bootPlugins
// (main.js) uses to decide which plugins may load. Proves the synced-vault
// RCE gate: a community plugin enabled in the synced community-plugins.json is
// NOT loaded unless it is also per-device trusted; core plugins bypass the gate.
//
// The HTML page at tests/plugin-consent-headless.html loads plugin_loader.js
// standalone and drives _selectEnabledPlugins directly, setting
// window.__TEST_RESULT__ = 'PASS' | 'FAIL'.
//
// RESIDUAL (manual, live-app only): first-boot of a vault whose synced
// community-plugins.json enables an untrusted plugin shows the skip notice and
// does not execute the plugin's main.js in a real Tauri webview.

const { test, expect } = require('@playwright/test');

test.describe('Plugin consent gate — headless', () => {
  test('_selectEnabledPlugins gates untrusted community plugins, passes core', async ({ page }) => {
    const consoleErrors = [];
    const pageErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => {
      pageErrors.push(err.message);
    });

    await page.goto('/tests/plugin-consent-headless.html');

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
