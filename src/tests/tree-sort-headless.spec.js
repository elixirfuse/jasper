// Headless regression test: the file explorer's "change sort order" button
// must re-request the tree from the backend with the new sort mode, not sort
// the depth-first VAULT list in place (which detached children from their
// parent folders). See tests/tree-sort-headless.html.

const { test, expect } = require('@playwright/test');

test('cycle-sort-order re-requests a per-directory sorted tree', async ({ page }) => {
  const consoleErrors = [];
  page.on('console', msg => { if (msg.type() === 'error') consoleErrors.push(msg.text()); });

  await page.goto('/tests/tree-sort-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });

  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) {
    console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label}${d.detail ? '\n         ' + d.detail : ''}`);
  }
  expect(await page.evaluate(() => window.__TEST_FAILURES__)).toBe(0);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
  expect(consoleErrors).toEqual([]);
});
