// EH-0010 headless acceptance test — CodeMirror 6 editor wiring.
// Covers: CM6 mount on file open, edit → onChange → debounced save, vim
// toggle persistence, and editor teardown on reading-view toggle.
//
// The HTML page at tests/editor-headless.html:
//   - Stubs window.JasperEditor with a fake that captures onChange and records
//     reconfigure/destroy calls (avoids loading the heavy real bundle).
//   - Stubs window.__TAURI__.core.invoke for read_file/write_file/...
//   - Drives openFileInEditor → renderEditorForActiveTab → simulated edit →
//     saveActiveTab, then toggleVimMode and toggleReadingView.
//   - Sets window.__TEST_RESULT__ = 'PASS' | 'FAIL' and window.__TEST_DETAILS__.
//
// RESIDUAL (manual, macOS runtime-only): the real CM6 bundle in the Tauri webview.

const { test, expect } = require('@playwright/test');

test.describe('EH-0010 editor (CM6) — headless acceptance', () => {
  test('mount → edit → save; vim toggle persists; reading view unmounts editor', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/editor-headless.html');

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
