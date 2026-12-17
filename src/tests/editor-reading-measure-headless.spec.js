// Edit / reading measure parity (editor-reading-measure-headless.html).
const { test, expect } = require('@playwright/test');

test('edit and reading views wrap prose identically', async ({ page }) => {
  await page.setViewportSize({ width: 1700, height: 6000 });
  await page.goto('/tests/editor-reading-measure-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
});
