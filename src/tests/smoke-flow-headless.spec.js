// EH-0013 headless smoke test — open-vault -> render-tree -> open-file -> edit -> save
// Covers the primary wiring smoke flow with a mock window.__TAURI__ backend.
//
// The HTML page at tests/smoke-flow-headless.html:
//   - Stubs window.__TAURI__.core.invoke for set_vault, read_file, write_file.
//   - Calls api.setVault() and asserts VAULT is populated.
//   - Calls renderFileTree() and asserts file items appear in #file-tree.
//   - Calls openFileInEditor() and asserts a tab is created + read_file is invoked.
//   - Simulates editing (sets tab.content / dirty) and asserts dirty state.
//   - Calls saveActiveTab() and asserts write_file is invoked and dirty is cleared.
//   - Sets window.__TEST_RESULT__ = 'PASS' | 'FAIL' and window.__TEST_DETAILS__.
//
// RESIDUAL (manual, macOS runtime-only): the same smoke flow against the real
// Tauri webview shows a real vault file's on-disk content.

const { test, expect } = require('@playwright/test');

test.describe('EH-0013 smoke flow — headless acceptance', () => {
  test('open-vault -> render-tree -> open-file -> edit -> save (mock-backed)', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/smoke-flow-headless.html');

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
