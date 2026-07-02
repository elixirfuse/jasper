// EH-0010 headless search test — results render + result-click navigation
// Covers:
//   Acceptance 1: mock window.__TAURI__ returns SearchHit[] for a query;
//     ranked results with snippets render in #search-results.
//   Acceptance 2: clicking a mock result fires openFileInEditor with the
//     path and the matched line_no; scroll-to-line logic targets the
//     matched line_no.
//
// RESIDUAL (manual, macOS runtime-only): typing in panel-search-input shows
// live ranked results; clicking a result opens the file and scrolls to the
// matched line.

const { test, expect } = require('@playwright/test');

test.describe('EH-0010 search — headless acceptance', () => {
  test('results render with snippets + result click fires openFileInEditor', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/search-headless.html');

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
