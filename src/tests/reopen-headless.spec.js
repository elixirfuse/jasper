// EH-0001 headless acceptance test — cold-start vault reopen selection.
// Drives pickBootVault (boot_select.js) through the open-flag / newest-ts /
// single-fallback / null cases. Multi-different-vault reopen is deferred
// (ADR-0001); this proves exactly ONE vault is ever chosen.
//
// RESIDUAL (manual, macOS runtime-only): quit with a vault open, relaunch, and
// confirm that vault reopens; explicit "Close vault" then relaunch shows the
// picker instead.

const { test, expect } = require('@playwright/test');

test.describe('EH-0001 cold-start vault reopen — headless acceptance', () => {
  test('pickBootVault selects one vault by open-flag / newest-ts / single-fallback', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/reopen-headless.html');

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
