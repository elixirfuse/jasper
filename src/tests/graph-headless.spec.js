// EH-0018 headless graph test — edges come from the metadata cache.
// Covers:
//   Acceptance 1: drawGraph() calls api.getGraphEdges() (the cache is the single
//     source of truth for link edges, not a re-derived link map).
//   Acceptance 2: drawGraph() initialises the canvas and starts the animation
//     loop without throwing with real edge data.
//
// RESIDUAL (manual, macOS runtime-only): the rendered graph shows real link
// edges between nodes in the running app.

const { test, expect } = require('@playwright/test');

test.describe('EH-0018 graph — headless acceptance', () => {
  test('drawGraph reads real edges from the cache and renders without throwing', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/graph-headless.html');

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
