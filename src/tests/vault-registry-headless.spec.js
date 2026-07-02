// EH-0009 headless acceptance test — vault registry + native picker wiring.
// Verifies that api.js registry wrappers call the right Rust commands with the
// right arg shape, and that selectVault() drives add_vault -> open_vault using
// the native dialog (with a window.prompt fallback when the dialog is absent).
//
// RESIDUAL (manual, macOS runtime-only): the real OS folder picker, the on-disk
// jasper.json persistence, and startup pruning against real paths.

const { test, expect } = require('@playwright/test');

test.describe('EH-0009 vault registry + picker — headless acceptance', () => {
  test('registry wrappers + selectVault wiring (native picker, prompt fallback, cancel)', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/vault-registry-headless.html');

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
