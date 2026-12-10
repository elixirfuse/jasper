// Per-vault editor prefs against the real CM6 bundle (cm-prefs-headless.html).
// In-page assertions cover gutters/attributes/paste; this spec adds real
// keystrokes for auto_pair_brackets and smart_indent_lists, which CM6 only
// applies to genuine input events.
const { test, expect } = require('@playwright/test');

test.describe('CM6 per-vault editor prefs', () => {
  test('prefs compartment toggles real editor behavior', async ({ page }) => {
    await page.goto('/tests/cm-prefs-headless.html');
    await page.waitForFunction(() => typeof window.__TEST_RESULT__ === 'string', { timeout: 10_000 });
    const details = await page.evaluate(() => window.__TEST_DETAILS__ || []);
    for (const d of details) console.log(`  ${d.pass ? 'PASS' : 'FAIL'}  ${d.label} ${d.detail}`);
    expect(await page.evaluate(() => window.__TEST_RESULT__)).toBe('PASS');

    const content = page.locator('.cm-content');
    const doc = () => page.evaluate(() => window.__ed.getDoc());
    const reset = (prefs) => page.evaluate((p) => { window.__ed.setDoc(''); window.__ed.reconfigure({ prefs: p }); }, prefs);

    await reset({});
    await content.click();
    await page.keyboard.type('(');
    expect(await doc(), 'auto_pair_brackets on').toBe('()');

    await reset({ auto_pair_brackets: false });
    await content.click();
    await page.keyboard.type('(');
    expect(await doc(), 'auto_pair_brackets off').toBe('(');

    await reset({});
    await content.click();
    await page.keyboard.type('- a');
    await page.keyboard.press('Enter');
    expect(await doc(), 'smart_indent_lists on').toBe('- a\n- ');

    await reset({ smart_indent_lists: false });
    await content.click();
    await page.keyboard.type('- a');
    await page.keyboard.press('Enter');
    expect(await doc(), 'smart_indent_lists off').toBe('- a\n');
  });
});
