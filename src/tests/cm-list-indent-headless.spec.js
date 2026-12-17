// CM6 list hanging indent against the real bundle (cm-list-indent-headless.html).
const { test, expect } = require('@playwright/test');

test('wrapped list items hang under their text', async ({ page }) => {
  await page.goto('/tests/cm-list-indent-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
});
