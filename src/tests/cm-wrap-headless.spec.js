// CM6 line wrapping against the real bundle (cm-wrap-headless.html).
const { test, expect } = require('@playwright/test');

test('CM6 editor wraps long lines instead of scrolling sideways', async ({ page }) => {
  await page.goto('/tests/cm-wrap-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
});
