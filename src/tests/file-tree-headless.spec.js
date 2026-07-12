// EH-0003 (B3) headless regression test — sidebar right-click no longer arms
// inline rename.
//
// The HTML page at tests/file-tree-headless.html:
//   - Renders a real .file-item via file_tree.js's renderFileTree().
//   - Wires the real events_inline_title.js focusout -> rename-commit path.
//   - Dispatches a genuine 'contextmenu' event on the .file-item and asserts
//     the event still opens the context menu (preventDefault side) but does
//     NOT bubble to a document-level listener (stopPropagation side, the
//     EH-0003 fix), and that the inline-title element stays unfocused/
//     unedited with no invoke fired as a result.
//   - Sets window.__TEST_RESULT__ = 'PASS' | 'FAIL' and window.__TEST_DETAILS__.
//
// RESIDUAL (manual, macOS runtime-only): in `cargo tauri dev`, right-click a
// file, then press a key and click away, and confirm the filename is
// unchanged.

const { test, expect } = require('@playwright/test');

test.describe('EH-0003 sidebar right-click — headless acceptance', () => {
  test('contextmenu on a file-item does not arm the inline-title rename', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/file-tree-headless.html');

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
