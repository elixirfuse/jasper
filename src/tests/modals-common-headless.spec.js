// EH-0005 headless acceptance test — shared #tooltip positioner viewport clamp.
// Covers: right-edge clamp (left + offsetWidth <= innerWidth), left-edge clamp
// (left >= 0, e.g. left-rail icons), bottom-edge flip-above, and native title
// suppression/restoration on hover/mouseout.
//
// EH-0009 addition: mouseover on a status-right icon (footer.status-bar
// .status-right markup) shows the shared #tooltip with that icon's title
// text, proving the document-wide delegation in setupTooltips() covers
// status-bar icons specifically (not just toolbar/rail buttons).
//
// Security addition: showContextMenu escapes `label`/`shortcut` at the sink —
// a markup-looking label renders as text, creates no element, and the item's
// action still fires on click.
//
// The HTML page at tests/modals-common-headless.html loads data.js ($ helper)
// and modals_common.js (setupTooltips, the unit under test), dispatches real
// mouseover/mouseout events, and measures the real #tooltip element's
// getBoundingClientRect()/offsetWidth, setting window.__TEST_RESULT__.
//
// RESIDUAL (manual, macOS runtime-only): hovering the actual rightmost
// toolbar icons and left-rail icons in `cargo tauri dev` to confirm the fix
// visually (no mid-word clipping, no overlap with adjacent panel content).

const { test, expect } = require('@playwright/test');

test.describe('EH-0005 tooltip positioner — headless acceptance', () => {
  test('viewport clamp + edge offset + flip-above + title suppression', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => consoleErrors.push('PAGEERROR: ' + err.message));

    await page.goto('/tests/modals-common-headless.html');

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
