// EH-0006 headless acceptance test — frontend CLI event handlers.
// Covers: registerCliListener subscribes to the four cli:// events, and each
// handler routes correctly — open-file → openFileInEditor, search → panel +
// seeded input, command → handleAction, open-vault → api.openVault + re-render.
//
// The HTML page at tests/cli-headless.html loads main.js, stubs
// window.__TAURI__.event.listen to capture subscriptions, then replays each
// event through the captured handler and asserts on the recorded callee calls.
//
// RESIDUAL (manual, macOS runtime-only): a real `jasper file=…` invocation
// through the socket daemon / single-instance callback against the Tauri webview.

const { test, expect } = require('@playwright/test');

test.describe('EH-0006 CLI frontend handlers — headless acceptance', () => {
  test('registerCliListener wires cli://open-vault / open-file / search / command', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/cli-headless.html');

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
