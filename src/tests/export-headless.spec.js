// Headless acceptance checks for Export modal, PDF export, context menus,
// state resets, and 16-language localization parity.

const { test, expect } = require('@playwright/test');
const fs = require('fs');
const path = require('path');

test.describe('export & pdf — headless', () => {
  test('export formats, scopes, progress, PDF, context menus, and 16-language parity', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });

    await page.goto('/tests/export-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

    const result = await page.evaluate(() => window.__TEST_RESULT__);
    const failures = await page.evaluate(() => window.__TEST_FAILURES__);
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);

    for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
    if (consoleErrors.length > 0) console.log('  Console errors:', consoleErrors);

    expect(failures).toBe(0);
    expect(result).toBe('PASS');
  });

  // On macOS Tauri replaces window.print with `plugin:webview|print`, which
  // core:default leaves out: without this line PDF export is refused.
  test('the app windows may print, web pages in wv-* views may not', () => {
    const dir = path.join(__dirname, '../../src-tauri/capabilities');
    const grants = fs.readdirSync(dir)
      .map(f => JSON.parse(fs.readFileSync(path.join(dir, f), 'utf8')))
      .filter(c => c.permissions.includes('core:webview:allow-print'));
    expect(grants.map(c => c.identifier)).toEqual(['default']);
    expect(grants[0].webviews).toEqual(['main', 'floating-*', 'vault-*']);
    expect(grants[0].remote).toBeUndefined();
  });
});
