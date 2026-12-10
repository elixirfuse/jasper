// Security regression test — the delegated `[data-action]` click handler
// (core/events.js) must not run app commands for content rendered from a
// note (`.reading-view-body`, `.page-preview`).
//
// Both markdown sanitizers used to pass every `data-*` attribute through, so
// a note's raw `<span data-action="create-base">` drove the app on click (the
// CVE-2026-104077 shape). They now allowlist four attributes by name (covered
// by parse/render.rs tests and the reading-view fixture); this spec covers the
// second layer at the consumer, which must hold even if a `data-action`
// survives the sanitizers.
//
// The HTML page at tests/data-action-guard-headless.html loads the REAL
// core/events.js with no-op stubs for everything else bindEvents() wires and a
// spy in place of handleAction, dispatches real click events, and sets
// window.__TEST_RESULT__.
//
// RESIDUAL (manual, macOS runtime-only): in `cargo tauri dev`, open a note
// containing raw `<span data-action="create-base">go</span>` in the reading
// view and confirm clicking it does nothing.

const { test, expect } = require('@playwright/test');

test.describe('Security — data-action guard for rendered note content', () => {
  test('planted data-action in rendered content never dispatches; app controls still do', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });
    page.on('pageerror', err => consoleErrors.push('PAGEERROR: ' + err.message));

    await page.goto('/tests/data-action-guard-headless.html');

    // Wait until the test suite signals completion.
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
