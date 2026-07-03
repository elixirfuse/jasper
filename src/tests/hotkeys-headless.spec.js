// EH-0016 headless acceptance test — hotkey registry + matcher + persistence.
// Covers: DEFAULT_HOTKEYS seeding, matchChord (Mod accepts Cmd/Ctrl, modifier
// exactness), chordToDisplay (macOS symbols), eventToChord (capture + lowercase
// + bare-modifier rejection), setHotkey + debounced saveHotkeys, the input
// guard in dispatchCommand, and mergeHotkeys override-wins.
//
// The HTML page at tests/hotkeys-headless.html loads hotkeys.js (+ data.js /
// api.js), stubs window.__TAURI__, and drives the registry functions, setting
// window.__TEST_RESULT__ = 'PASS' | 'FAIL'.
//
// RESIDUAL (manual, macOS runtime-only): real key events in the Tauri webview
// against the live registry, and the rebind capture flow in the settings panel.

const { test, expect } = require('@playwright/test');

test.describe('EH-0016 hotkeys registry — headless acceptance', () => {
  test('matchChord / chordToDisplay / eventToChord / setHotkey / input guard / merge', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/hotkeys-headless.html');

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
