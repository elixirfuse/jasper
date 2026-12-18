// Pele must not spin in microtasks when WebKit reports fonts loading with a resolved
// document.fonts.ready (pele-fonts-headless.html). That spin hung the editor on first launch.
const { test, expect } = require('@playwright/test');

test('Pele yields to the event loop while fonts report loading', async ({ page }) => {
  await page.goto('/tests/pele-fonts-headless.html');
  await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 15_000 });
  const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
  for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
  expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');
});
