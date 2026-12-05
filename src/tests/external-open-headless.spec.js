// "Open file from outside the vault…" headless acceptance test.
// Verifies core/external_open.js: picker -> open_external_file -> the normal
// cli://open-vault + cli://open-file dispatch (real listeners.js), cancel and
// rejection handling, no wrong-vault open after a failed switch, and that
// OS-originated app://open-external events only act in their target window.
//
// RESIDUAL (manual, runtime-only): the real native file picker, Finder/Explorer
// "Open with" + double-click via bundle.fileAssociations (packaged build), and
// macOS RunEvent::Opened / Windows-Linux argv delivery.

const { test, expect } = require('@playwright/test');

test.describe('Open external file — headless acceptance', () => {
  test('picker, routing, failure handling and window targeting', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/external-open-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);
    for (const d of details) {
      console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(result, `${failures} assertion(s) failed`).toBe('PASS');
  });
});
