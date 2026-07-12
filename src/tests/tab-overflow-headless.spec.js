// EH-0006 headless acceptance test — tab-bar overflow handling (L3).
//
// The HTML page at tests/tab-overflow-headless.html loads the REAL
// workspace.js/views.js/modals_common.js modules against a fixed-width
// .tab-bar so the real browser layout engine actually overflows it, then
// asserts: (1) renderTabs() creates exactly one .tab-overflow indicator when
// (and only when) the strip overflows, carrying a translated title/aria-label
// (tabs.more_tabs); (2) clicking it opens the real context-menu widget
// listing hidden tabs; (3) picking a hidden-tab menu item activates that tab
// and dismisses the menu.
//
// RESIDUAL (manual, macOS runtime-only): open many tabs in `cargo tauri dev`
// and confirm there's no hard clip against the sidebar edge and the overflow
// control visually reveals hidden tabs.

const { test, expect } = require('@playwright/test');

test.describe('EH-0006 tab-bar overflow handling — headless acceptance', () => {
  test('renderTabs creates .tab-overflow only when it overflows; menu lists and activates hidden tabs', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => consoleErrors.push(String(err)));

    await page.goto('/tests/tab-overflow-headless.html');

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
