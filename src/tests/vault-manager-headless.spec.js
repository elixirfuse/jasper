// Vault-manager headless acceptance test — modal wiring.
// Verifies openVaultManager renders one row per listVaults entry, a row click
// drives open_vault, the create sub-form drives create_vault { parent, name },
// a row's remove button drives remove_vault + re-render, and a non-dismissable
// open hides the close button.
//
// RESIDUAL (manual, macOS runtime-only): the real OS folder picker, on-disk
// mkdir + Welcome.md seeding, and the live boot auto-open.

const { test, expect } = require('@playwright/test');

test.describe('Vault manager — headless acceptance', () => {
  test('list/open/create/remove wiring + non-dismissable close button', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/vault-manager-headless.html');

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
