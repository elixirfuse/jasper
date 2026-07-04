// EH-0019 backlinks list headless test — right-sidedock panel.
// Covers:
//   Acceptance 1: renderBacklinksPanel() calls api.getBacklinks() (the cache is
//     the single source of truth for backlinks) and renders one row per hit.
//   Acceptance 2: each row carries data-path (source_path) + data-line (line_no)
//     for the click-to-open delegation in events.js.
//   Acceptance 3: non-vault tabs (empty/pathless/graph/canvas) show the
//     empty-state and produce no rows; a vault tab with zero hits shows
//     "No backlinks".
//   Acceptance 4: clicking a .backlink-item calls openFileInEditor with the
//     linking file's basename + path + line.
//   Acceptance 5: snippet text is HTML-escaped (a <script> payload renders as
//     inert text, not a live element).
//
// RESIDUAL (manual, macOS runtime-only): the panel refreshes live as the active
// file changes in the running app.

const { test, expect } = require('@playwright/test');

test.describe('EH-0019 backlinks list — headless acceptance', () => {
  test('right-sidedock list reads backlinks from the cache and wires click-to-open', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/backlinks-headless.html');

    // Wait until the async test suite signals completion.
    await page.waitForFunction(
      () => typeof window.__TEST_RESULT__ === 'string',
      { timeout: 15_000 }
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
