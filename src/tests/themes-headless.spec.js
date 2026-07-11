// Theme system Phase C headless acceptance test.
// Verifies (against a stubbed window.__TAURI__.core.invoke) that:
//   - applyTheme sets data-theme for built-ins
//   - applyColorScheme sets .theme-dark/.theme-light on <html> and <body>
//   - _initThemesControl populates the select (built-ins + community) + Manage
//   - a community theme injects <style id="jasper-theme-css"> + body.theme-community
//   - a theme.css referencing a remote resource is rejected by the JS guard
//
// RESIDUAL (manual, macOS runtime-only): drop a real .jasper/themes/<name>/ and
// confirm it appears/applies; an @import theme is refused; edits hot-reload.

const { test, expect } = require('@playwright/test');

test.describe('theme system Phase C — headless acceptance', () => {
  test('themes apply, populate the control, inject community CSS, and reject remote refs', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });

    await page.goto('/tests/themes-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result   = await page.evaluate(() => window.__TEST_RESULT__);
    const details  = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__ || 0);

    for (const d of details) {
      const prefix = d.pass ? 'PASS' : 'FAIL';
      console.log(`  ${prefix}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    }
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });
});
