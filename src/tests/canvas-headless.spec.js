// EH-0007 headless canvas test — JSONCanvas parsing + first-slice
// render/pan/zoom for the .canvas view.
// Covers:
//   Acceptance: parseCanvasFile() parses a fixture .canvas JSON into the
//     expected node/edge counts (dropping unknown-type nodes and dangling
//     edges) and rejects malformed JSON / non-object roots by throwing
//     CanvasParseError rather than crashing.
//   Acceptance: mountCanvasScene() renders without throwing, and wheel-zoom /
//     background-drag pan work against canvas/interactions.js.
//
// RESIDUAL (manual, macOS runtime-only): opening a real .canvas file in
// cargo tauri dev renders its nodes/edges and pan/zoom feels right under the
// Tauri webview's real mouse/wheel input.

const { test, expect } = require('@playwright/test');

test.describe('EH-0007 canvas — headless acceptance', () => {
  test('parseCanvasFile + mountCanvasScene render without throwing and pan/zoom clamp correctly', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/canvas-headless.html');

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
