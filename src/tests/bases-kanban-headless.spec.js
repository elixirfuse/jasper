// Bases Kanban + groups headless test (bases-kanban-headless.html).
// Kanban render, drag-drop -> set_frontmatter_property / rename_entry
// (file.folder), collapse, Groups menu (hide/reorder/add), Showing X of Y.
// RESIDUAL (manual): real drag gestures + on-disk writes in cargo tauri dev.


const { test, expect } = require('@playwright/test');

test.describe('Bases kanban + groups — headless acceptance', () => {
  test('kanban render, drag-drop writes, collapse, group menu, X of Y', async ({ page }) => {
    const consoleErrors = [];
    page.on('console', msg => {
      if (msg.type() === 'error') consoleErrors.push(msg.text());
    });

    await page.goto('/tests/bases-kanban-headless.html');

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
