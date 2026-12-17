// CM6 editor teardown against the real bundle (cm-lifecycle-headless.html).
const { test, expect } = require('@playwright/test');

test('CM6 destroy() releases the host click listener', async ({ page }) => {
  await page.goto('/tests/cm-lifecycle-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
});
